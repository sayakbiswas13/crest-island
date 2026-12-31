//! The top bar: one docked, never-activating window per monitor, plus two
//! drop-down windows per monitor (media panel, control center), all driven
//! by one set of springs and fed by the integrations in `island-system`.
//!
//! Windows never move or resize during an animation: the bar is docked once
//! (as an appbar, which reserves its strip of screen), and the panel window
//! is placed before it opens. Everything that moves, moves inside them.
//!
//! A hidden control window owns timers, commands and system notifications,
//! so bars can come and go with monitors.

use std::cell::RefCell;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use island_core::layout::{bar as BAR, control as CONTROL, panel as PANEL};
use island_core::{
    control_origin, hit_test_bar, hit_test_bar_right, hit_test_control, hit_test_panel,
    opens_calendar, opens_notifications, panel_origin, target_view, ExpandTrigger, Hit,
    Interaction, InteractionEvent, InteractionOutput, Mode, MorphMirror, Panel, Tuning, View,
};
use island_render::content::age;
use island_render::control::{
    app_menu_hit, hit as control_hit, knob_value, slider_value, MAX_NOTICES, MAX_ROWS,
};
use island_render::gfx::DeviceKind;
use island_render::theme::Theme;
use island_render::{
    AppRow, BarScene, CalendarView, Composition, ControlHit, ControlScene, ControlView, DeviceRow,
    Gfx, IconImage, KeyView, Knob, MediaView, Motion, NetworkList, NetworkRow, NoticeList,
    NoticeRow, Page, PanelScene, Quick, QuickView, Slider, SoundView, StatusItem, TimerView,
    Toggle, TIMER_ADDS,
};
use island_system::{
    BackgroundApp, Battery, Device, Event, Icon, MediaAction, MediaState, Mixer, Network, Networks,
    Notices, QuickState, RadioKind, RadioState, System, VolumeState,
};
use windows::core::{Error, Result};
use windows::Win32::Foundation::{
    COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Power::{
    RegisterPowerSettingNotification, SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED,
    ES_SYSTEM_REQUIRED,
};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE,
    TRACKMOUSEEVENT, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::Input::{
    RegisterRawInputDevices, RAWINPUTDEVICE, RIDEV_INPUTSINK, RIDEV_REMOVE,
};
use windows::Win32::UI::Shell::{ShellExecuteW, ABN_FULLSCREENAPP, ABN_POSCHANGED};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::UI::Composition::Desktop::DesktopWindowTarget;

use crate::appbar;
use crate::frames::FrameMonitor;
use crate::lab::Lab;
use crate::util::{
    clock_text, contains, cursor_pos, first_day_of_week, format_date, local_today, monitors,
    ms_to_next_minute, pcwstr, time_text, wide, Clock, MonitorInfo, Rng,
};

/// The hidden control window. Tests and scripts find the app by this class
/// and title and post [`WM_ISLAND_CMD`] to it.
pub const CONTROL_CLASS: &str = "CrestIslandControl";
pub const BAR_CLASS: &str = "CrestIslandBar";
pub const PANEL_CLASS: &str = "CrestIslandPanel";
/// How far left of the monitor's right edge a drop-down can sit, DIPs: the
/// control window is this much wider than the drop-down.
const CONTROL_TRAVEL: f32 = 280.0;
pub const CONTROLS_CLASS: &str = "CrestIslandControls";
pub const TITLE: &str = "Crest Island";
pub const TEST_TITLE: &str = "Crest Island (test)";

/// Commands from the motion lab and the self-test driver (wParam = command,
/// lParam = value).
pub const WM_ISLAND_CMD: u32 = WM_APP + 1;
const WM_ISLAND_REDRAW: u32 = WM_APP + 2;
/// Appbar notifications for a bar window (wParam = `ABN_*`).
const WM_APPBAR: u32 = WM_APP + 3;
/// A background integration has queued an event.
const WM_ISLAND_SYSTEM: u32 = WM_APP + 4;
/// A drop-down window stopped being the active one (posted to itself, so
/// it is handled outside the call that caused it).
const WM_ISLAND_KEYLOST: u32 = WM_APP + 5;
/// Longest password the field takes (64 hexadecimal digits is the longest
/// Windows accepts).
const KEY_MAX: usize = 64;

pub const CMD_GOTO: usize = 1;
pub const CMD_SLOW: usize = 2;
pub const CMD_REDUCED: usize = 3;
pub const CMD_TRIGGER: usize = 4;
pub const CMD_QUIT: usize = 5;

const TIMER_DEADLINE: usize = 1;
const TIMER_ANIM: usize = 2;
const TIMER_STRESS: usize = 3;
const TIMER_REPLAY: usize = 4;
const TIMER_CLOCK: usize = 5;
/// `GUID_BATTERY_PERCENTAGE_REMAINING` ("Power Setting GUIDs" on Microsoft Learn).
const BATTERY_PERCENTAGE_REMAINING: windows::core::GUID =
    windows::core::GUID::from_u128(0xa7ad8041_b45a_4cae_87a3_eecbb468a9e1);
/// Re-reads the pointer shortly after the last raw movement. Measured on
/// build 26300: WM_INPUT can arrive before GetCursorPos reflects the move, so
/// the final event of a fast flick would otherwise be judged at the old
/// position and an open panel would stay open (selftest `clickthrough`).
const TIMER_POINTER: usize = 6;
const POINTER_SETTLE_MS: u32 = 12;
/// Advances the media position once a second, only while its panel is open.
const TIMER_MEDIA: usize = 7;
/// Fires once, a while after the last motion ended: the bar then hands its
/// idle memory back to Windows (`give_back_idle_memory`).
const TIMER_REST: usize = 8;
/// Removes the plain start-up strips once the bar is on screen.
const TIMER_SPLASH: usize = 9;
/// One shot at the moment the timer's or the stopwatch's shown second
/// changes, or the timer runs out.
const TIMER_WORK: usize = 10;
/// A finished timer sounds again until it is put away.
const TIMER_RING: usize = 11;
const RING_EVERY_MS: u32 = 2500;
const RINGS: u8 = 4;
/// How long the strips stay behind the bar after it is made. Read off the
/// screen: with the solid bar the wallpaper never showed in between, and with
/// glass the tone goes strip, a little lighter, then settles over about
/// 150 ms. Keeping the strips in FRONT for this long was tried and removed:
/// it delayed the finished bar by about 40 ms.
const SPLASH_HOLD_MS: u32 = 60;
const REST_AFTER_MS: u32 = 10_000;

/// "TaskbarCreated": broadcast by Explorer when it (re)starts, at which point
/// it has forgotten every appbar.
/// <https://learn.microsoft.com/windows/win32/shell/taskbar#taskbar-creation-notification>
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

pub struct Options {
    pub base: Mode,
    pub trigger: ExpandTrigger,
    /// Ignore the pointer for state changes (click-through test).
    pub inert: bool,
    pub click_log: Option<PathBuf>,
    pub test_instance: bool,
    pub lab: bool,
    pub stress_seconds: Option<f64>,
    pub report: Option<PathBuf>,
    /// Keep the state that tests and the lab ask for: real events still
    /// update what is displayed, but do not add or remove chips.
    pub fixed: bool,
}

/// A drop-down window. It lets every click through except while the pointer
/// is over its shape (see `App::hit_now`).
struct Popup {
    hwnd: HWND,
    rect: RECT,
    visible: bool,
    transparent: bool,
    /// Where its drop-down sits inside the window, DIPs from the left.
    shift: f32,
    _target: DesktopWindowTarget,
}

impl Popup {
    fn create(
        app: &AppParts<'_>,
        class: &str,
        root: &windows::UI::Composition::Visual,
        size: (f32, f32),
    ) -> Result<Self> {
        let (class, title) = (wide(class), wide(TITLE));
        // SAFETY: class is registered; every pointer outlives the call.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                pcwstr(&class),
                pcwstr(&title),
                WS_POPUP,
                0,
                0,
                size.0 as i32,
                size.1 as i32,
                None,
                None,
                Some(app.hinstance),
                None,
            )?
        };
        // "The layered window will not become visible until the
        // SetLayeredWindowAttributes or UpdateLayeredWindow function has been
        // called." (It showed without, but this is what the page asks for.)
        // <https://learn.microsoft.com/windows/win32/winmsg/window-features#layered-windows>
        // SAFETY: our own window, just created.
        unsafe {
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
        }
        Ok(Self {
            hwnd,
            rect: RECT::default(),
            visible: false,
            shift: 0.0,
            transparent: true,
            _target: app.comp.attach(hwnd, root)?,
        })
    }

    fn place(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.rect = RECT {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        };
        let t = std::time::Instant::now();
        // SAFETY: our own window.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        took(
            if self.visible {
                "window placed (already shown)"
            } else {
                "window shown"
            },
            t,
        );
        self.visible = true;
    }

    fn hide(&mut self) {
        if self.visible {
            self.visible = false;
            self.set_transparent(true);
            // SAFETY: our own window.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    fn set_transparent(&mut self, on: bool) {
        if self.transparent == on {
            return;
        }
        self.transparent = on;
        // SAFETY: our own window.
        unsafe {
            let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let bit = WS_EX_TRANSPARENT.0 as isize;
            SetWindowLongPtrW(
                self.hwnd,
                GWL_EXSTYLE,
                if on { ex | bit } else { ex & !bit },
            );
        }
    }
}

/// One monitor's bar and drop-downs.
struct MonitorBar {
    info: MonitorInfo,
    scale: f32,
    bar: HWND,
    /// Where the bar is docked, physical pixels.
    bar_rect: RECT,
    scene: BarScene,
    _bar_target: DesktopWindowTarget,
    panel: Popup,
    panel_scene: PanelScene,
    control: Popup,
    control_scene: ControlScene,
    /// Bar x (DIPs) the control window is centred under; `None` puts it at
    /// the right edge, under the control center button.
    control_anchor: Option<f32>,
    registered: bool,
    /// A fullscreen app is showing on this monitor.
    fullscreen: bool,
}

/// A network's password being typed. It lives here only until it is handed
/// to Windows or the page is left, and is never written or logged.
struct KeyEntry {
    network: Network,
    text: String,
    show: bool,
    busy: bool,
    error: String,
    /// The window that had the keyboard before the page took it.
    back_to: HWND,
}

/// The last state each integration reported.
struct SysState {
    volume: Option<VolumeState>,
    /// A first volume report has arrived (later ones are changes).
    volume_seen: bool,
    battery: Option<Battery>,
    radios: [RadioState; 2],
    brightness: Option<u8>,
    media: Option<MediaState>,
    wifi_name: Option<String>,
    /// `None` until the list has been asked for and answered.
    networks: Option<Networks>,
    devices: Vec<Device>,
    /// `Some(muted)` with a microphone.
    mic: Option<bool>,
    /// Devices, microphone level and app volumes; read when the Sound page
    /// opens. Names are held in memory only.
    mixer: Mixer,
    /// Programs running without a window, as last listed.
    apps: Vec<BackgroundApp>,
    /// The row a right click armed for "End task".
    apps_armed: Option<usize>,
    /// Rows of that list scrolled off the top by the wheel.
    apps_scroll: usize,
    /// The item of the open row menu under the pointer.
    apps_menu_hot: Option<usize>,
    /// This app is holding the PC and display awake.
    awake: bool,
    /// Hotspot and energy saver; `None` until first read.
    quick: Option<QuickState>,
    /// A fresh look for Wi-Fi networks is running.
    wifi_scanning: bool,
    /// The list holds only the saved networks (no location access).
    wifi_limited: bool,
    /// The network being joined or left, and the word shown on its row.
    wifi_busy: Option<(String, &'static str)>,
    /// The same for a Bluetooth device.
    bt_busy: Option<(String, &'static str)>,
    /// The password page, while it is open.
    key: Option<KeyEntry>,
    /// Battery page: the power button waiting for its second click.
    power_armed: Option<usize>,
    /// `None` until first read. Held in memory only, never written anywhere.
    notices: Option<Notices>,
    /// Why the last change was refused, shown in the control center.
    note: String,
}

pub struct App {
    /// The control window.
    pub hwnd: HWND,
    hinstance: HINSTANCE,
    comp: Composition,
    gfx: Rc<Gfx>,
    motion: Rc<Motion>,
    monitors: Vec<MonitorBar>,
    mirror: MorphMirror,
    interaction: Interaction,
    pub tuning: Tuning,
    clock: Clock,
    inert: bool,
    /// Window with a pending `WM_MOUSELEAVE` request.
    tracking: Option<isize>,
    /// Monitor whose bar was used last; its panel is the one that opens.
    active: usize,
    last_hit: Hit,
    raw_input: bool,
    hot_button: Option<usize>,
    pressed_button: Option<usize>,
    system: Option<System>,
    sys: SysState,
    fixed: bool,
    /// A `--test-instance`: the only kind that accepts test presses.
    test_instance: bool,
    /// Notifications scrolled off above the first row shown.
    notice_scroll: usize,
    /// The month the calendar shows, as (year, month).
    cal_month: (i32, u32),
    /// What the pointer is over in the control center.
    hot_control: Option<ControlHit>,
    /// A press on the bar's right end, and the page it asks for.
    bar_press: Option<Page>,
    /// Pointer is over / pressing the control center button on a bar.
    button_hot: bool,
    button_pressed: bool,
    /// A slider being dragged, and the monitor it is on.
    dragging: Option<(Slider, usize)>,
    /// A Sound page level being dragged, and on which monitor.
    knob: Option<(Knob, usize)>,
    /// The control pressed in the control center; it acts if the release
    /// lands on it too.
    pressed_control: Option<ControlHit>,
    /// Which page of the control center is showing.
    page: Page,
    media_timer: bool,
    /// The countdown and the stopwatch of the timer page; while either runs
    /// chip A shows it.
    timer: island_core::Timer,
    watch: island_core::Stopwatch,
    /// What chip A last showed (text, grown line).
    chip_text: (String, String),
    /// How many more times a finished timer still sounds.
    rings_left: u8,
    click_log: Option<File>,
    anim_until: f64,
    anim_timer: bool,
    pub shown_mode: Mode,
    pub prev_mode: Mode,
    replay_to: Option<Mode>,
    pub transitions: u64,
    pub frames: FrameMonitor,
    pub lab: Option<Lab>,
    stress: Option<Stress>,
    pub trigger: ExpandTrigger,
    quitting: bool,
    /// The plain strips shown before the bar could draw; removed shortly
    /// after the bar is up.
    splash: Option<crate::splash::Splash>,
}

struct Stress {
    rng: Rng,
    until: Option<f64>,
    report: Option<PathBuf>,
    start_memory: (usize, usize),
}

thread_local! {
    static APP: RefCell<Option<Box<App>>> = const { RefCell::new(None) };
}

/// Run `f` with the app, unless it is already borrowed further up the stack
/// (a Win32 call made by the app re-entering a window procedure).
pub fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut slot) => slot.as_deref_mut().map(f),
        Err(_) => None,
    })
}

/// `CREST_TRACE=1`: how long a step of answering input took, on stderr.
/// Windows' own alarm sound, once, without waiting for it; the plain
/// attention sound if this PC has no alarm sound set.
/// "The sound is played asynchronously and PlaySound returns immediately
/// after beginning the sound." `SND_NODEFAULT`: "If the sound cannot be
/// found, PlaySound returns silently without playing the default sound."
/// <https://learn.microsoft.com/previous-versions/dd743680(v=vs.85)>
/// The alarm's name is the sound event Windows lists under Sounds
/// ("Notification.Looping.Alarm", in the registry's AppEvents); the page
/// names only the older events, so the documented "SystemExclamation" is
/// used when that event has no sound. Seen here: an asynchronous call
/// answers TRUE for a name that does not exist too, so which to play is
/// decided by looking, not by the answer. `CREST_NO_SOUND=1` keeps it
/// silent (tests).
fn play_alarm() {
    use windows::core::w;
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
    if std::env::var_os("CREST_NO_SOUND").is_some() {
        return;
    }
    let name = if crate::util::alarm_sound_set() {
        w!("Notification.Looping.Alarm")
    } else {
        w!("SystemExclamation")
    };
    // SAFETY: constant, terminated strings; the call does not keep them.
    unsafe {
        let _ = PlaySoundW(name, None, SND_ALIAS | SND_ASYNC | SND_NODEFAULT);
    }
}

/// "If this parameter is NULL, any currently playing waveform sound is
/// stopped." (same page)
fn stop_alarm() {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_FLAGS};
    // SAFETY: a null name is the documented way to stop.
    unsafe {
        let _ = PlaySoundW(windows::core::PCWSTR::null(), None, SND_FLAGS(0));
    }
}

fn tracing() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CREST_TRACE").is_some())
}

/// Kept in memory and written out when the bar quits: writing each line as
/// it happens cost about 5 ms after a pause and showed up as time taken by
/// whatever step came next.
static TOOK: std::sync::Mutex<Vec<(String, f64)>> = std::sync::Mutex::new(Vec::new());

fn took(what: &str, since: std::time::Instant) {
    if tracing() {
        let ms = since.elapsed().as_secs_f64() * 1000.0;
        if let Ok(mut log) = TOOK.lock() {
            log.push((what.to_string(), ms));
        }
    }
}

fn write_took() {
    if let Ok(mut log) = TOOK.lock() {
        for (what, ms) in log.drain(..) {
            eprintln!("took {ms:6.2} ms  {what}");
        }
    }
}

fn diag(context: &str, r: Result<()>) {
    if let Err(e) = r {
        eprintln!("crest-island: {context}: {e}");
    }
}

fn mode_from_index(i: isize) -> Mode {
    Mode::ALL[i.clamp(0, Mode::ALL.len() as isize - 1) as usize]
}

pub fn mode_index(m: Mode) -> isize {
    Mode::ALL.iter().position(|x| *x == m).unwrap_or(0) as isize
}

/// Hand this process's idle memory back to Windows: every page it is not
/// using right now leaves its working set and comes back, unchanged, when
/// next touched. Documented for `SetProcessWorkingSetSize` with both sizes
/// `(SIZE_T)-1`. Private bytes do not change; the memory in use does.
/// `CREST_NO_REST=1` turns it off, for comparing.
pub fn give_back_idle_memory() {
    use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    if std::env::var_os("CREST_NO_REST").is_some() {
        return;
    }
    // SAFETY: the pseudo-handle of this process; no pointers.
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// (working set, private bytes) of this process.
pub fn memory_usage() -> (usize, usize) {
    use windows::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: the EX struct begins with PROCESS_MEMORY_COUNTERS and the size
    // passed tells the API which layout it is filling.
    unsafe {
        let _ = K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut c as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            size,
        );
    }
    (c.WorkingSetSize, c.PrivateUsage)
}

fn width(r: &RECT) -> i32 {
    r.right - r.left
}

fn window_scale(hwnd: HWND) -> f32 {
    // GetDpiForWindow, not GetDpiForMonitor: this thread is per-monitor aware.
    // <https://learn.microsoft.com/windows/win32/api/shellscalingapi/nf-shellscalingapi-getdpiformonitor>
    // SAFETY: plain query on our own window.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

fn bar_height_px(scale: f32) -> i32 {
    (BAR::HEIGHT * scale).round() as i32
}

impl MonitorBar {
    /// Create the bar and drop-down windows for one monitor, dock the bar
    /// and show it.
    fn create(app: &AppParts<'_>, info: MonitorInfo, view: View) -> Result<Self> {
        let (bar_class, title) = (wide(BAR_CLASS), wide(TITLE));
        // SAFETY: class is registered; every pointer outlives the call.
        let bar = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                pcwstr(&bar_class),
                pcwstr(&title),
                WS_POPUP,
                info.rect.left,
                info.rect.top,
                width(&info.rect),
                BAR::HEIGHT as i32,
                None,
                None,
                Some(app.hinstance),
                None,
            )?
        };
        let scale = window_scale(bar);
        let scene = BarScene::new(
            app.gfx,
            app.motion,
            width(&info.rect) as f32 / scale,
            scale,
            view,
            &clock_text(),
        )?;
        let panel_scene =
            PanelScene::new(app.gfx, app.motion, scale, view.panel == Panel::Activity)?;
        let control_scene =
            ControlScene::new(app.gfx, app.motion, scale, view.panel == Panel::Control)?;
        let bar_target = app.comp.attach(bar, &scene.root()?)?;
        let panel = Popup::create(
            app,
            PANEL_CLASS,
            &panel_scene.root()?,
            (PANEL::WINDOW_WIDTH, PANEL::WINDOW_HEIGHT),
        )?;
        let control = Popup::create(
            app,
            CONTROLS_CLASS,
            &control_scene.root()?,
            (CONTROL::WINDOW_WIDTH, CONTROL::WINDOW_HEIGHT),
        )?;
        let mut me = Self {
            info,
            scale,
            bar,
            bar_rect: RECT::default(),
            scene,
            _bar_target: bar_target,
            panel,
            panel_scene,
            control,
            control_scene,
            control_anchor: None,
            registered: false,
            fullscreen: false,
        };
        me.dock(true);
        // SAFETY: our own window.
        unsafe {
            let _ = ShowWindow(me.bar, SW_SHOWNOACTIVATE);
        }
        Ok(me)
    }

    /// Reserve the strip and move the bar into it. With `force` false the
    /// reservation is only renewed if the system would now place the bar
    /// somewhere else (so answering `ABN_POSCHANGED` cannot loop).
    fn dock(&mut self, force: bool) {
        let scale = window_scale(self.bar);
        let height = bar_height_px(scale);
        if !self.registered {
            self.registered = appbar::register(self.bar, WM_APPBAR);
            if !self.registered {
                eprintln!(
                    "crest-island: the system refused to register the bar; space is not reserved"
                );
            }
        }
        let scale_changed = (scale - self.scale).abs() > 1e-3;
        if !force
            && !scale_changed
            && appbar::query_top(self.bar, &self.info.rect, height) == self.bar_rect
        {
            return;
        }
        let rc = if self.registered {
            appbar::dock_top(self.bar, &self.info.rect, height)
        } else {
            RECT {
                bottom: self.info.rect.top + height,
                ..self.info.rect
            }
        };
        self.bar_rect = rc;
        self.scale = scale;
        diag(
            "bar scale",
            self.scene.set_scale(scale, width(&rc) as f32 / scale),
        );
        diag("panel scale", self.panel_scene.set_scale(scale));
        diag("control scale", self.control_scene.set_scale(scale));
        let after = if self.fullscreen {
            HWND_BOTTOM
        } else {
            HWND_TOPMOST
        };
        // SAFETY: our own window.
        unsafe {
            let _ = SetWindowPos(
                self.bar,
                Some(after),
                rc.left,
                rc.top,
                width(&rc),
                rc.bottom - rc.top,
                SWP_NOACTIVATE,
            );
        }
        for which in [Panel::Activity, Panel::Control] {
            if self.popup(which).visible {
                self.place(which);
            }
        }
    }

    fn popup(&mut self, which: Panel) -> &mut Popup {
        if which == Panel::Control {
            &mut self.control
        } else {
            &mut self.panel
        }
    }

    /// Where on the bar the item that opens `page` is: (left, right) in DIPs.
    fn page_zone(&self, page: Page) -> Option<(f32, f32)> {
        let w = width(&self.bar_rect) as f32 / self.scale;
        let item = match page {
            Page::Main => return None,
            Page::Notifications => {
                // Even padding around the bell and its count (the bell's
                // slot has spare room at its right).
                let left = island_core::bell_left(w);
                return Some((left - 1.0, left + BAR::BELL_WIDTH - 4.0));
            }
            Page::Calendar | Page::Timer => {
                let right = w - BAR::EDGE_PAD;
                return Some((right - BAR::CLOCK_WIDTH - 6.0, right + 6.0));
            }
            Page::Wifi | Page::WifiKey => StatusItem::Wifi,
            Page::Bluetooth => StatusItem::Bluetooth,
            Page::Sound | Page::Output | Page::Input => StatusItem::Volume,
            Page::Battery => StatusItem::Battery,
            Page::Apps => StatusItem::Apps,
        };
        self.scene.status_zone(w, item)
    }

    /// Show a drop-down window in its place under the bar, kept on this
    /// monitor: the media panel under chip A, the control center at the right.
    fn place(&mut self, which: Panel) {
        let s = self.scale;
        let monitor_width = width(&self.info.rect) as f32 / s;
        let (ox, w, h) = match which {
            Panel::Control => {
                // The window stays put, wide enough for every bar item; the
                // drop-down moves inside it (a window cannot glide, a visual
                // can), centred under its item and kept on the monitor.
                let right = control_origin(monitor_width).0;
                let left = (right - CONTROL_TRAVEL)
                    .max(8.0 - CONTROL::MARGIN)
                    .min(right);
                let at = match self.control_anchor {
                    Some(cx) => {
                        (cx - (CONTROL::RIGHT - CONTROL::OPEN_WIDTH * 0.5)).clamp(left, right)
                    }
                    None => right,
                };
                let item = self.control_anchor.unwrap_or(
                    island_core::control_button_left(monitor_width) + BAR::CONTROL_WIDTH * 0.5,
                );
                // It grows out of the bar item above it.
                self.control_scene.set_pop_origin(item - at);
                self.control.shift = at - left;
                let t = std::time::Instant::now();
                diag("shift", self.control_scene.set_shift(at - left));
                took("place: shift", t);
                (
                    left,
                    CONTROL::WINDOW_WIDTH + (right - left),
                    CONTROL::WINDOW_HEIGHT,
                )
            }
            _ => (
                panel_origin(monitor_width).0,
                PANEL::WINDOW_WIDTH,
                PANEL::WINDOW_HEIGHT,
            ),
        };
        let x = self.info.rect.left + (ox * s).round() as i32;
        let y = self.bar_rect.bottom;
        self.popup(which)
            .place(x, y, (w * s).ceil() as i32, (h * s).ceil() as i32);
    }

    fn set_fullscreen(&mut self, on: bool) {
        // "If it is opening, the appbar must drop to the bottom of the
        // z-order", and restore itself when the last one has closed.
        // <https://learn.microsoft.com/windows/win32/shell/application-desktop-toolbars>
        self.fullscreen = on;
        if on {
            self.panel.hide();
            self.control.hide();
        }
        let after = if on { HWND_BOTTOM } else { HWND_TOPMOST };
        // SAFETY: our own window.
        unsafe {
            let _ = SetWindowPos(
                self.bar,
                Some(after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    fn destroy(&mut self) {
        // The bar's WM_DESTROY handler unregisters the appbar.
        // SAFETY: our own windows.
        unsafe {
            let _ = DestroyWindow(self.panel.hwnd);
            let _ = DestroyWindow(self.control.hwnd);
            let _ = DestroyWindow(self.bar);
        }
    }
}

/// The shared pieces a new [`MonitorBar`] is built from.
struct AppParts<'a> {
    hinstance: HINSTANCE,
    comp: &'a Composition,
    gfx: &'a Rc<Gfx>,
    motion: &'a Rc<Motion>,
}

impl App {
    fn now(&self) -> f64 {
        self.clock.now()
    }

    pub fn is_liquid(&self) -> bool {
        self.monitors.first().is_some_and(|m| m.scene.is_liquid())
    }

    pub fn device_kind(&self) -> DeviceKind {
        self.gfx.kind()
    }

    pub fn monitor_count(&self) -> usize {
        self.monitors.len()
    }

    fn parts(&self) -> AppParts<'_> {
        AppParts {
            hinstance: self.hinstance,
            comp: &self.comp,
            gfx: &self.gfx,
            motion: &self.motion,
        }
    }

    /// What the pointer is over right now, and on which monitor.
    fn hit_now(&mut self, now: f64) -> (Hit, Option<usize>) {
        // A slider drag owns the pointer wherever it goes.
        if let Some((_, i)) = self.dragging {
            return (Hit::ControlPanel, Some(i));
        }
        if let Some((_, i)) = self.knob {
            return (Hit::ControlPanel, Some(i));
        }
        let p = cursor_pos();
        let shape = self.mirror.shape(now);
        let pressed = self.interaction.is_pressed();
        // SAFETY: plain query.
        let under = unsafe { WindowFromPoint(p) };
        for (i, m) in self.monitors.iter_mut().enumerate() {
            if under == m.bar && contains(&m.bar_rect, p) {
                let (x, y) = (
                    (p.x - m.bar_rect.left) as f32 / m.scale,
                    (p.y - m.bar_rect.top) as f32 / m.scale,
                );
                let bar_width = width(&m.bar_rect) as f32 / m.scale;
                let hit = match hit_test_bar(&shape, x, y) {
                    // A status icon opens its page, like the bell.
                    Hit::Outside if m.scene.status_item_at(bar_width, x).is_some() => Hit::Control,
                    Hit::Outside => hit_test_bar_right(bar_width, x, y),
                    chip => chip,
                };
                return (hit, Some(i));
            }
            let scale = m.scale;
            for (popup, kind) in [
                (&mut m.panel, Hit::Panel),
                (&mut m.control, Hit::ControlPanel),
            ] {
                if !popup.visible {
                    continue;
                }
                let (x, y) = (
                    (p.x - popup.rect.left) as f32 / scale - popup.shift,
                    (p.y - popup.rect.top) as f32 / scale,
                );
                let inside = if kind == Hit::Panel {
                    hit_test_panel(&shape, x, y)
                } else {
                    hit_test_control(&shape, x, y)
                } != Hit::Outside;
                let mut over = contains(&popup.rect, p) && inside;
                if over && popup.transparent {
                    // Become hittable, then make sure this really is the
                    // window under the pointer (another topmost window may
                    // cover it).
                    popup.set_transparent(false);
                    // SAFETY: plain query.
                    over = unsafe { WindowFromPoint(p) } == popup.hwnd;
                } else if over {
                    over = under == popup.hwnd;
                }
                popup.set_transparent(!over && !pressed);
                if over {
                    return (kind, Some(i));
                }
            }
        }
        (Hit::Outside, None)
    }

    /// Pointer position inside monitor `i`'s control center window, in DIPs.
    /// Which page a click at the pointer, on the right end of monitor `i`'s
    /// bar, asks for: the bell and the date open the notifications.
    fn bar_page(&self, i: usize) -> Page {
        let (m, p) = (&self.monitors[i], cursor_pos());
        let px = (p.x - m.bar_rect.left) as f32 / m.scale;
        let width = (m.bar_rect.right - m.bar_rect.left) as f32 / m.scale;
        if let Some(item) = m.scene.status_item_at(width, px) {
            match item {
                StatusItem::Battery => Page::Battery,
                StatusItem::Volume => Page::Sound,
                StatusItem::Wifi => Page::Wifi,
                StatusItem::Bluetooth => Page::Bluetooth,
                StatusItem::Apps => Page::Apps,
            }
        } else if opens_calendar(width, px) {
            Page::Calendar
        } else if opens_notifications(width, px) {
            Page::Notifications
        } else {
            Page::Main
        }
    }

    fn control_point(&self, i: usize) -> (f32, f32) {
        let (m, p) = (&self.monitors[i], cursor_pos());
        (
            (p.x - m.control.rect.left) as f32 / m.scale - m.control.shift,
            (p.y - m.control.rect.top) as f32 / m.scale,
        )
    }

    /// Re-evaluate what is under the pointer. Called on pointer movement and,
    /// while a shape is animating, on a timer (a shape can move under a still
    /// pointer).
    fn pointer_update(&mut self) {
        let now = self.now();
        let (hit, monitor) = self.hit_now(now);
        // Windows gives this app no notification change event (see
        // island-system/src/notifications.rs), so the count is also read
        // again whenever the pointer comes onto the bar.
        if self.last_hit == Hit::Outside && hit != Hit::Outside {
            if let Some(system) = &self.system {
                system.refresh_notices();
                system.refresh_quick();
            }
        }
        self.last_hit = hit;
        let hot = match (hit, monitor) {
            (Hit::Panel, Some(i)) if self.interaction.panel() == Panel::Activity => {
                let m = &self.monitors[i];
                let p = cursor_pos();
                let (x, y) = (
                    (p.x - m.panel.rect.left) as f32 / m.scale,
                    (p.y - m.panel.rect.top) as f32 / m.scale,
                );
                let enabled = m.panel_scene.enabled();
                m.panel_scene
                    .button_rects()
                    .iter()
                    .position(|(bx, by, bw, bh)| x >= *bx && x < bx + bw && y >= *by && y < by + bh)
                    .filter(|b| enabled[*b])
            }
            _ => None,
        };
        if hot != self.hot_button {
            if let Some(old) = self.hot_button {
                self.each_panel("button", |p, t| p.set_button(old, false, false, t));
            }
            if let Some(new) = hot {
                let pressed = self.pressed_button == Some(new);
                self.each_panel("button", |p, t| p.set_button(new, true, pressed, t));
            }
            self.hot_button = hot;
        }
        let on_button =
            hit == Hit::Control && monitor.is_none_or(|i| self.bar_page(i) == Page::Main);
        if on_button != self.button_hot {
            self.button_hot = on_button;
            self.sync_control_button();
        }
        // The bar item under the pointer is lit, like the button.
        let tuning = self.tuning;
        for (i, m) in self.monitors.iter_mut().enumerate() {
            let zone = if hit == Hit::Control && monitor == Some(i) && on_button {
                Some(BarScene::control_zone(width(&m.bar_rect) as f32 / m.scale))
            } else if hit == Hit::Control && monitor == Some(i) {
                let p = cursor_pos();
                let px = (p.x - m.bar_rect.left) as f32 / m.scale;
                let w = width(&m.bar_rect) as f32 / m.scale;
                let page = if let Some(item) = m.scene.status_item_at(w, px) {
                    match item {
                        StatusItem::Battery => Page::Battery,
                        StatusItem::Volume => Page::Sound,
                        StatusItem::Wifi => Page::Wifi,
                        StatusItem::Bluetooth => Page::Bluetooth,
                        StatusItem::Apps => Page::Apps,
                    }
                } else if opens_calendar(w, px) {
                    Page::Calendar
                } else {
                    Page::Notifications
                };
                m.page_zone(page)
            } else {
                None
            };
            diag("hover item", m.scene.set_hover_item(zone, &tuning));
        }
        let over = match (hit, monitor, self.dragging) {
            (Hit::ControlPanel, Some(i), None) if !self.inert => {
                let (x, y) = self.control_point(i);
                self.hit_at(x, y).filter(|h| {
                    !matches!(
                        h,
                        ControlHit::Track(..) | ControlHit::Level(..) | ControlHit::Seek(..)
                    )
                })
            }
            _ => None,
        };
        // The open row menu: its item under the pointer is lit in the
        // drawing; the menu goes when the pointer leaves the drop-down.
        let menu_hot = match over {
            Some(ControlHit::Menu(k)) => Some(k),
            _ => None,
        };
        let left = hit != Hit::ControlPanel && self.sys.apps_armed.is_some();
        if menu_hot != self.sys.apps_menu_hot || left {
            self.sys.apps_menu_hot = menu_hot;
            if left {
                self.sys.apps_armed = None;
            }
            self.push_controls();
        }
        let over = over.filter(|h| !matches!(h, ControlHit::Menu(_)));
        if over != self.hot_control {
            self.hot_control = over;
            self.each_control("hover", |c, t| c.hover(over, t));
        }
        if let Some((slider, i)) = self.dragging {
            let value = slider_value(self.control_point(i).0);
            self.drag_to(slider, value);
        }
        if let Some((knob, i)) = self.knob {
            let value = knob_value(knob, self.control_point(i).0);
            self.knob_to(knob, value);
        }
        if !self.inert {
            let out = self.interaction.handle(InteractionEvent::Pointer(hit), now);
            self.apply(out, now);
        }
        self.reschedule(now);
    }

    fn each_panel(&mut self, context: &str, f: impl Fn(&mut PanelScene, &Tuning) -> Result<()>) {
        let tuning = self.tuning;
        for m in &mut self.monitors {
            diag(context, f(&mut m.panel_scene, &tuning));
        }
    }

    fn each_control(
        &mut self,
        context: &str,
        f: impl Fn(&mut ControlScene, &Tuning) -> Result<()>,
    ) {
        let tuning = self.tuning;
        for m in &mut self.monitors {
            diag(context, f(&mut m.control_scene, &tuning));
        }
    }

    fn sync_control_button(&mut self) {
        let (hot, pressed) = (self.button_hot, self.button_pressed);
        // The button is lit for the control center itself; a page opened
        // from its own bar item lights that item.
        let showing = self.interaction.panel() == Panel::Control;
        let open = showing && self.page == Page::Main;
        let page = self.page;
        let tuning = self.tuning;
        for m in &mut self.monitors {
            diag(
                "control button",
                m.scene.set_control_button(hot, pressed, open, &tuning),
            );
            let zone = match (showing, page) {
                (false, _) => None,
                (true, Page::Main) => {
                    let w = width(&m.bar_rect) as f32 / m.scale;
                    Some(BarScene::control_zone(w))
                }
                (true, page) => m.page_zone(page),
            };
            diag("active item", m.scene.set_active(zone, &tuning));
        }
    }

    fn press_chips(&self, down: bool) {
        for m in &self.monitors {
            diag("press", m.scene.press(down, &self.tuning));
        }
    }

    fn apply(&mut self, out: InteractionOutput, now: f64) {
        match out.press {
            // Press feedback goes to whatever is under the pointer.
            Some(true) => match self.last_hit {
                Hit::Main | Hit::Bubble => self.press_chips(true),
                Hit::Control => {
                    self.button_pressed = true;
                    self.sync_control_button();
                }
                _ => {}
            },
            Some(false) => {
                self.press_chips(false);
                if self.button_pressed {
                    self.button_pressed = false;
                    self.sync_control_button();
                }
            }
            None => {}
        }
        if out.mode.is_some() {
            self.apply_view(now);
        }
    }

    /// Move everything to what the interaction state now asks for.
    fn apply_view(&mut self, now: f64) {
        let view = self.interaction.view();
        let mode = self.interaction.mode();
        let goal = target_view(view);
        if mode != self.shown_mode {
            self.prev_mode = self.shown_mode;
            self.shown_mode = mode;
        }
        let t = std::time::Instant::now();
        self.open_popups(view.panel);
        took("view: windows", t);
        // The page is left alone while the drop-down closes (changing it then
        // showed through the fade); it is chosen again before the next open.
        let tuning = self.tuning;
        if tuning.reduced_motion {
            let fade = Tuning::REDUCED_FADE * tuning.time_scale;
            self.mirror.snap(goal, now);
            diag("morph", self.motion.step_to(goal, fade));
            for m in &self.monitors {
                diag("fade", m.scene.blink(fade));
                diag("fade", m.panel_scene.blink(fade));
                diag("fade", m.control_scene.blink(fade));
            }
        } else {
            let cmds = self.mirror.retarget(goal, &tuning, now);
            took("view: retargeted", t);
            diag("morph", self.motion.morph_to(&cmds));
        }
        took("view: springs", t);
        for m in &mut self.monitors {
            diag("content", m.scene.show(view, &tuning));
            diag(
                "content",
                m.panel_scene.show(view.panel == Panel::Activity, &tuning),
            );
            diag(
                "content",
                m.control_scene.show(view.panel == Panel::Control, &tuning),
            );
        }
        took("view: scenes shown", t);
        self.sync_control_button();
        if view.panel == Panel::Activity {
            self.push_media();
        }
        self.sync_media_timer();
        took("view: button and media", t);
        let floor = now + 0.3 * f64::from(tuning.time_scale);
        self.anim_until = self.mirror.settle_time(0.25).max(floor);
        self.transitions += 1;
        if self.lab.is_some() || self.stress.is_some() {
            self.frames.set_active(true);
        }
        if let Some(lab) = &self.lab {
            lab.sync_state(mode);
        }
    }

    /// Show the window of the drop-down that is opening, on the monitor
    /// whose bar was used last (still closed; the springs open it), and
    /// start watching the pointer everywhere.
    fn open_popups(&mut self, panel: Panel) {
        if panel == Panel::None {
            return;
        }
        let active = self.active.min(self.monitors.len().saturating_sub(1));
        let t = std::time::Instant::now();
        if let Some(m) = self.monitors.get_mut(active) {
            if !m.fullscreen {
                m.place(panel);
            }
        }
        took("open: placed", t);
        self.set_raw_input(true);
        took("open: raw input on", t);
    }

    /// Hide the windows of drop-downs that have finished closing.
    fn close_idle_popups(&mut self) {
        let panel = self.interaction.panel();
        for m in &mut self.monitors {
            if panel != Panel::Activity {
                m.panel.hide();
            }
            if panel != Panel::Control {
                m.control.hide();
            }
        }
        if panel == Panel::None {
            self.set_raw_input(false);
        }
    }

    // ---- real state from the integrations ----

    fn media_view(&self) -> Option<MediaView> {
        let m = self.sys.media.as_ref()?;
        let now = std::time::Instant::now();
        Some(MediaView {
            title: m.title.clone(),
            artist: m.artist.clone(),
            playing: m.playing,
            timeline: m.position(now).zip(m.timeline.map(|t| t.1)),
            can_toggle: m.can_toggle,
            can_next: m.can_next,
            can_previous: m.can_previous,
            can_seek: m.can_seek,
            art: m.art.as_ref().map(|a| (a.side, a.bgra.clone())),
        })
    }

    fn timer_view(&self) -> TimerView {
        let now = self.now();
        TimerView {
            time: island_core::clock_text(self.timer.left(now), true),
            phase: self.timer.phase(),
            can_start: self.timer.can_start(),
            watch: island_core::clock_text(self.watch.elapsed(now), false),
            watch_running: self.watch.running(),
            watch_zero: self.watch.is_zero(),
        }
    }

    /// Bring everything that shows the timer or the stopwatch up to date:
    /// chip A on the bar (there while a timer is set going or the stopwatch
    /// runs), the open page, the sound when a timer runs out, and the one
    /// wake-up for the next change. Nothing ticks while nothing counts.
    fn sync_clockwork(&mut self) {
        use island_core::TimerPhase;
        let now = self.now();
        let finished = self.timer.tick(now);
        let phase = self.timer.phase();
        let shown = phase != TimerPhase::Idle || self.watch.running();
        let text = match phase {
            TimerPhase::Done => "Done".to_owned(),
            TimerPhase::Idle => island_core::clock_text(self.watch.elapsed(now), false),
            _ => island_core::clock_text(self.timer.left(now), true),
        };
        let line = if phase == TimerPhase::Done {
            "Timer finished"
        } else {
            ""
        };
        if !self.fixed {
            if shown && (self.chip_text.0 != text || self.chip_text.1 != line) {
                for m in &self.monitors {
                    diag("timer chip", m.scene.set_chip(&text, line));
                }
                self.chip_text = (text, line.to_owned());
            }
            let base = if shown { Mode::Compact } else { Mode::Idle };
            if self.interaction.base() != base {
                self.signal(InteractionEvent::SetBase(base), now);
            }
            if finished {
                // The chip grows to say so, and the alarm sounds.
                self.signal(InteractionEvent::Peek, now);
                self.rings_left = RINGS;
                self.ring();
            }
            self.reschedule(now);
        }
        if phase != TimerPhase::Done && self.rings_left > 0 {
            self.rings_left = 0;
            stop_alarm();
            // SAFETY: timer on our own window.
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_RING);
            }
        }
        if matches!(self.page, Page::Timer | Page::Calendar)
            && self.monitors.iter().any(|m| m.control.visible)
        {
            self.push_controls();
        }
        // The next moment something shown changes: the second's turn of
        // whichever counts, or the timer's own deadline.
        let to_turn = |v: f64| v - v.floor();
        let mut next: Option<f64> = None;
        let mut sooner = |t: f64| next = Some(next.map_or(t, |n: f64| n.min(t)));
        if phase == TimerPhase::Running {
            let left = self.timer.left(now);
            sooner(
                if to_turn(left) > 0.0 {
                    to_turn(left)
                } else {
                    1.0
                }
                .min(left),
            );
        }
        if self.watch.running() {
            sooner(1.0 - to_turn(self.watch.elapsed(now)));
        }
        if let (TimerPhase::Done, Some(t)) = (phase, self.timer.deadline()) {
            sooner(t - now);
        }
        // SAFETY: timer on our own window.
        unsafe {
            match next {
                Some(t) => {
                    let ms = (t * 1000.0).ceil().max(1.0) as u32 + 3;
                    SetTimer(Some(self.hwnd), TIMER_WORK, ms, None);
                }
                None => {
                    let _ = KillTimer(Some(self.hwnd), TIMER_WORK);
                }
            }
        }
    }

    /// Sound the alarm of a finished timer, and again after a pause until
    /// it has sounded [`RINGS`] times or the timer is put away.
    fn ring(&mut self) {
        let done = self.timer.phase() == island_core::TimerPhase::Done;
        // SAFETY: timers on our own window.
        unsafe {
            if done && self.rings_left > 0 {
                self.rings_left -= 1;
                play_alarm();
                SetTimer(Some(self.hwnd), TIMER_RING, RING_EVERY_MS, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_RING);
            }
        }
    }

    fn push_media(&mut self) {
        let Some(view) = self.media_view() else {
            return;
        };
        let tuning = self.tuning;
        for m in &mut self.monitors {
            // Chip A is the timer's; only the test modes that hold a chip
            // in place still show the media title there.
            if self.fixed {
                diag("media", m.scene.set_media(Some(&view)));
            }
            diag("media", m.panel_scene.set_media(&view, &tuning));
        }
    }

    fn push_status(&mut self) {
        let battery = self
            .sys
            .battery
            .filter(|b| b.present)
            .map(|b| (b.percent, b.charging, b.on_ac));
        let volume = self.sys.volume;
        let toggle = |s: RadioState| match s {
            RadioState::On => Toggle::On,
            RadioState::Off => Toggle::Off,
            RadioState::Unavailable => Toggle::Unavailable,
        };
        let wifi = (toggle(self.sys.radios[0]), self.sys.wifi_name.is_some());
        let bluetooth = (
            toggle(self.sys.radios[1]),
            self.sys.devices.iter().any(|d| d.connected),
        );
        let notices = match &self.sys.notices {
            Some(Notices::List(list)) => Some(list.len()),
            Some(Notices::NoAccess) => Some(0),
            Some(Notices::Unavailable) | None => None,
        };
        for m in &mut self.monitors {
            diag("radios", m.scene.set_radios(wifi, bluetooth));
            diag("notices", m.scene.set_notices(notices));
            diag("battery", m.scene.set_battery(battery));
            if let Some(v) = volume {
                diag("volume", m.scene.set_volume(v.level, v.muted));
            }
        }
    }

    fn control_view(&self) -> ControlView {
        let toggle = |s: RadioState| match s {
            RadioState::On => Toggle::On,
            RadioState::Off => Toggle::Off,
            RadioState::Unavailable => Toggle::Unavailable,
        };
        let plain = |s: RadioState| match s {
            RadioState::On => "On",
            RadioState::Off => "Off",
            RadioState::Unavailable => "Not available",
        };
        let wifi_line = match (self.sys.radios[0], &self.sys.wifi_name) {
            (RadioState::On, Some(name)) => name.clone(),
            (RadioState::On, None) => "Not connected".into(),
            (other, _) => plain(other).into(),
        };
        let connected: Vec<&Device> = self.sys.devices.iter().filter(|d| d.connected).collect();
        let bluetooth_line = match (self.sys.radios[1], connected.as_slice()) {
            (RadioState::On, [one]) => one.name.clone(),
            (RadioState::On, [first, rest @ ..]) => format!("{} +{}", first.name, rest.len()),
            (other, _) => plain(other).into(),
        };
        let networks = match &self.sys.networks {
            None => NetworkList::Loading,
            Some(Networks::NeedsLocation) => NetworkList::NeedsLocation,
            Some(Networks::Unavailable) => NetworkList::Unavailable,
            Some(Networks::List(list)) => NetworkList::Rows(
                list.iter()
                    .map(|n| NetworkRow {
                        name: n.name.clone(),
                        signal: n.signal,
                        secured: n.secured,
                        connected: n.connected,
                        known: n.profile.is_some(),
                        busy: match &self.sys.wifi_busy {
                            Some((name, word)) if *name == n.name => word,
                            _ => "",
                        },
                    })
                    .collect(),
            ),
        };
        let notices = match &self.sys.notices {
            None => NoticeList::Loading,
            Some(Notices::NoAccess) => NoticeList::NoAccess,
            Some(Notices::Unavailable) => NoticeList::Unavailable,
            Some(Notices::List(list)) => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64);
                NoticeList::Rows(
                    list.iter()
                        .skip(self.notice_scroll)
                        .take(MAX_NOTICES)
                        .map(|n| NoticeRow {
                            app: n.app.clone(),
                            title: n.title.clone(),
                            body: n.body.clone(),
                            age: age(now - n.created),
                            icon: n.icon.as_ref().map(|icon| match icon {
                                Icon::Encoded(bytes) => IconImage::Encoded(bytes.clone()),
                                Icon::Pixels(w, h, bgra) => IconImage::Pixels(*w, *h, bgra.clone()),
                            }),
                        })
                        .collect(),
                    list.len(),
                )
            }
        };
        let today = local_today();
        let first_day = first_day_of_week();
        let (cal_year, cal_month) = self.cal_month;
        let calendar = CalendarView {
            year: cal_year,
            month: cal_month,
            title: format_date((cal_year, cal_month, 1), "MMMM yyyy"),
            today,
            weekday: format_date(today, "dddd"),
            date: format_date(today, "d MMMM"),
            time: time_text(),
            first_day,
            // 1 January 2024 was a Monday.
            day_names: std::array::from_fn(|i| {
                format_date((2024, 1, 1 + first_day + i as u32), "ddd")
                    .chars()
                    .take(2)
                    .collect()
            }),
        };
        ControlView {
            calendar,
            timer: self.timer_view(),
            notice_scroll: self.notice_scroll,
            battery: self
                .sys
                .battery
                .filter(|b| b.present)
                .map(|b| (b.percent, b.charging, b.on_ac)),
            battery_left: self.sys.battery.and_then(|b| b.seconds_left),
            power_armed: self.sys.power_armed,
            mic: self.sys.mic,
            apps: self
                .sys
                .apps
                .iter()
                .skip(self.sys.apps_scroll)
                .map(|a| AppRow {
                    name: a.name.clone(),
                    icon: a.icon.as_ref().map(|icon| match icon {
                        Icon::Encoded(bytes) => IconImage::Encoded(bytes.clone()),
                        Icon::Pixels(w, h, bgra) => IconImage::Pixels(*w, *h, bgra.clone()),
                    }),
                })
                .collect(),
            apps_armed: self
                .sys
                .apps_armed
                .and_then(|i| i.checked_sub(self.sys.apps_scroll)),
            apps_menu_hot: self.sys.apps_menu_hot,
            sound: SoundView {
                output: self.sys.mixer.output.clone(),
                input: self.sys.mixer.input.clone(),
                mic: self
                    .sys
                    .mic
                    .map(|muted| (self.sys.mixer.mic_level.unwrap_or(0.0), muted)),
                apps: self
                    .sys
                    .mixer
                    .apps
                    .iter()
                    .map(|a| (a.name.clone(), a.level, a.muted))
                    .collect(),
                outputs: self
                    .sys
                    .mixer
                    .outputs
                    .iter()
                    .map(|d| (d.name.clone(), d.default))
                    .collect(),
                inputs: self
                    .sys
                    .mixer
                    .inputs
                    .iter()
                    .map(|d| (d.name.clone(), d.default))
                    .collect(),
            },
            awake: self.sys.awake,
            quick: QuickView {
                hotspot: match self.sys.quick.map(|q| q.hotspot) {
                    Some(RadioState::On) => Toggle::On,
                    Some(RadioState::Off) => Toggle::Off,
                    _ => Toggle::Unavailable,
                },
                saver: self.sys.quick.is_some_and(|q| q.energy_saver),
                power_mode: self.sys.quick.and_then(|q| q.power_mode).map(usize::from),
            },
            notices,
            wifi: toggle(self.sys.radios[0]),
            wifi_line,
            bluetooth: toggle(self.sys.radios[1]),
            bluetooth_line,
            brightness: self.sys.brightness.map(|b| f32::from(b) / 100.0),
            volume: self.sys.volume.map(|v| (v.level, v.muted)),
            // Without the position, so the tile is only redrawn for a new
            // track or play state.
            media: self.media_view(),
            networks,
            wifi_searching: self.sys.wifi_scanning,
            wifi_limited: self.sys.wifi_limited,
            key: self
                .sys
                .key
                .as_ref()
                .map_or_else(KeyView::default, |k| KeyView {
                    name: k.network.name.clone(),
                    signal: k.network.signal,
                    typed: k.text.chars().count(),
                    shown: k.show.then(|| k.text.clone()),
                    ready: k.network.lock.key_fits(&k.text),
                    busy: k.busy,
                    error: k.error.clone(),
                }),
            devices: self
                .sys
                .devices
                .iter()
                .map(|d| DeviceRow {
                    name: d.name.clone(),
                    connected: d.connected,
                    audio: d.audio,
                    busy: match &self.sys.bt_busy {
                        Some((name, word)) if *name == d.name => word,
                        _ => "",
                    },
                })
                .collect(),
            note: self.sys.note.clone(),
        }
    }

    /// Show a page of the control center. Opening the Wi-Fi list looks for
    /// networks (Windows may ask for location access the first time).
    /// A click anywhere outside the bar and its drop-downs closes whatever
    /// is open. The click itself still reaches the app under it. Raw input
    /// arrives for presses as well as movement; the button state is the
    /// physical one.
    /// <https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-getasynckeystate>
    fn close_on_outside_click(&mut self) {
        if self.inert
            || self.last_hit != Hit::Outside
            || self.dragging.is_some()
            || self.knob.is_some()
            || self.interaction.panel() == Panel::None
        {
            return;
        }
        // SAFETY: plain queries.
        let down = unsafe {
            GetAsyncKeyState(i32::from(VK_LBUTTON.0)) < 0
                || GetAsyncKeyState(i32::from(VK_RBUTTON.0)) < 0
        };
        if down {
            self.close_panel();
        }
    }

    /// The wheel scrolls the notifications, a row per notch.
    fn on_wheel(&mut self, delta: i32) {
        if self.page == Page::Apps && delta != 0 {
            let most = self.sys.apps.len().saturating_sub(MAX_ROWS);
            let rows = (delta.unsigned_abs() as usize).div_ceil(120);
            let to = if delta < 0 {
                (self.sys.apps_scroll + rows).min(most)
            } else {
                self.sys.apps_scroll.saturating_sub(rows)
            };
            if to != self.sys.apps_scroll {
                self.sys.apps_scroll = to;
                self.push_controls();
            }
            return;
        }
        if self.page != Page::Notifications || delta == 0 {
            return;
        }
        let total = match &self.sys.notices {
            Some(Notices::List(list)) => list.len(),
            _ => 0,
        };
        let most = total.saturating_sub(MAX_NOTICES);
        let rows = (delta.unsigned_abs() as usize).div_ceil(120);
        let to = if delta < 0 {
            (self.notice_scroll + rows).min(most)
        } else {
            self.notice_scroll.saturating_sub(rows)
        };
        if to != self.notice_scroll {
            self.notice_scroll = to;
            self.push_controls();
        }
    }

    /// What a point of the open drop-down (its window's DIPs) lands on:
    /// the open row menu first, then the page under it.
    fn hit_at(&self, x: f32, y: f32) -> Option<ControlHit> {
        if self.page == Page::Apps {
            let row = self
                .sys
                .apps_armed
                .and_then(|i| i.checked_sub(self.sys.apps_scroll))
                .filter(|r| *r < MAX_ROWS);
            if let Some(k) = row.and_then(|r| app_menu_hit(r, x, y)) {
                return Some(ControlHit::Menu(k));
            }
        }
        control_hit(self.page, x, y)
    }

    /// A right click in a drop-down: on a row of the background-apps list
    /// it opens that row's menu (again on the same row: closes it).
    fn on_right_click(&mut self, hwnd: HWND) {
        if let Some(i) = self.monitors.iter().position(|m| m.control.hwnd == hwnd) {
            let (x, y) = self.control_point(i);
            self.right_click_at(x, y);
        }
    }

    fn right_click_at(&mut self, x: f32, y: f32) {
        if self.page != Page::Apps {
            return;
        }
        let row = match control_hit(self.page, x, y) {
            Some(ControlHit::Row(row) | ControlHit::Disconnect(row)) => {
                Some(row + self.sys.apps_scroll)
            }
            _ => None,
        };
        let row = row.filter(|r| *r < self.sys.apps.len());
        self.sys.apps_armed = row.filter(|r| self.sys.apps_armed != Some(*r));
        self.sys.apps_menu_hot = None;
        self.push_controls();
    }

    fn set_page(&mut self, page: Page) {
        if self.page == page {
            return;
        }
        if self.page == Page::WifiKey {
            self.end_key();
        }
        let t_page = std::time::Instant::now();
        self.page = page;
        self.sys.note.clear();
        self.sys.bt_busy = None;
        self.sys.power_armed = None;
        if page == Page::Battery {
            if let Some(system) = &self.system {
                system.refresh_quick();
            }
        }
        if page == Page::Wifi {
            self.scan_wifi();
        }
        if matches!(page, Page::Sound | Page::Output | Page::Input) {
            if let Some(system) = &self.system {
                system.refresh_mixer();
            }
        }
        if page == Page::Apps {
            self.sys.apps_armed = None;
            self.sys.apps_scroll = 0;
            if let Some(system) = &self.system {
                system.refresh_apps();
            }
        }
        if page == Page::Calendar {
            let (year, month, _) = local_today();
            self.cal_month = (year, month);
        }
        if page == Page::Notifications {
            self.notice_scroll = 0;
            if let Some(system) = &self.system {
                system.refresh_notices();
            }
        }
        took("page: refreshes asked", t_page);
        let t = std::time::Instant::now();
        self.push_controls();
        took("page: state pushed", t);
        self.sync_control_button();
        self.hot_control = None;
        self.each_control("page", |c, t| {
            c.hover(None, t)?;
            c.set_page(page, t)
        });
        took("page: drawn and switched", t);
        self.sync_media_timer();
    }

    fn scan_wifi(&mut self) {
        if self.sys.radios[0] == RadioState::On {
            if let Some(system) = &self.system {
                system.scan_wifi();
            }
        }
    }

    /// The progress line was pressed at `part` of its length: show the new
    /// place at once and ask the app playing to go there. What it really did
    /// comes back as a media event.
    fn seek_to(&mut self, part: f32) {
        let Some(m) = &mut self.sys.media else { return };
        let (true, Some((_, length))) = (m.can_seek, m.timeline) else {
            return;
        };
        let to = f64::from(part.clamp(0.0, 1.0)) * length;
        m.timeline = Some((to, length));
        m.at = std::time::Instant::now();
        if let Some(system) = &self.system {
            system.media(MediaAction::Seek(to));
        }
        self.push_controls();
    }

    /// Previous, play / pause or next (0, 1, 2) on the current session.
    fn media_button(&mut self, i: usize) {
        let action = [
            MediaAction::Previous,
            MediaAction::TogglePlay,
            MediaAction::Next,
        ][i.min(2)];
        let allowed = self.sys.media.as_ref().is_some_and(|m| match action {
            MediaAction::Previous => m.can_previous,
            MediaAction::TogglePlay => m.can_toggle,
            MediaAction::Next => m.can_next,
            MediaAction::Seek(_) => m.can_seek,
        });
        if !allowed {
            return;
        }
        if let Some(system) = &self.system {
            system.media(action);
        }
        if action == MediaAction::TogglePlay {
            // Show it at once; the session's own report confirms or
            // corrects it.
            if let Some(m) = &mut self.sys.media {
                let at = std::time::Instant::now();
                m.timeline = m.position(at).zip(m.timeline.map(|t| t.1));
                m.at = at;
                m.playing = !m.playing;
            }
            self.push_media();
            self.push_controls();
            self.sync_media_timer();
        }
    }

    /// A full click on something in the control center.
    fn control_clicked(&mut self, hit: ControlHit) {
        // A click on anything else lets go of an armed power button.
        if self.sys.power_armed.is_some() && !matches!(hit, ControlHit::Power(_)) {
            self.sys.power_armed = None;
            self.push_controls();
        }
        // With a row menu open, a click anywhere else only closes it.
        if self.sys.apps_armed.is_some() && !matches!(hit, ControlHit::Menu(_)) {
            self.sys.apps_armed = None;
            self.sys.apps_menu_hot = None;
            self.push_controls();
            return;
        }
        match hit {
            // An item of a background app's menu, in `APP_MENU` order.
            ControlHit::Menu(k) => {
                let app = self
                    .sys
                    .apps_armed
                    .and_then(|i| self.sys.apps.get(i))
                    .map(|a| a.path.clone());
                self.sys.apps_armed = None;
                self.sys.apps_menu_hot = None;
                if let (Some(path), Some(system)) = (app, &self.system) {
                    match k {
                        0 => open_target(path),
                        1 => system.quit_app(&path),
                        2 => system.end_app(&path),
                        _ => {
                            // Explorer's own switch for "open the folder
                            // with this item selected".
                            let _ = std::process::Command::new("explorer.exe")
                                .arg(format!("/select,{path}"))
                                .spawn();
                        }
                    }
                }
                self.push_controls();
            }
            ControlHit::WifiToggle => self.toggle_radio(0),
            ControlHit::BluetoothToggle => self.toggle_radio(1),
            ControlHit::WifiList => self.set_page(Page::Wifi),
            ControlHit::BluetoothList => self.set_page(Page::Bluetooth),
            ControlHit::Mute => self.toggle_mute(),
            ControlHit::Media(i) => self.media_button(i),
            ControlHit::Field => {}
            ControlHit::Reveal => {
                if let Some(k) = &mut self.sys.key {
                    k.show = !k.show;
                }
                self.push_controls();
            }
            ControlHit::Cancel => self.set_page(Page::Wifi),
            ControlHit::Join => self.key_submit(),
            ControlHit::Back => self.set_page(match self.page {
                Page::WifiKey => Page::Wifi,
                Page::Output | Page::Input => Page::Sound,
                Page::Timer => Page::Calendar,
                _ => Page::Main,
            }),
            ControlHit::Pick(input) => {
                self.set_page(if input { Page::Input } else { Page::Output })
            }
            // A background program: start it again, which brings a
            // single-instance app's window up.
            ControlHit::Row(i) if self.page == Page::Apps => {
                if let Some(app) = self.sys.apps.get(i + self.sys.apps_scroll) {
                    open_target(app.path.clone());
                }
            }
            // Its "more" button opens the row's menu, like a right click.
            ControlHit::Disconnect(i) if self.page == Page::Apps => {
                self.sys.apps_armed =
                    Some(i + self.sys.apps_scroll).filter(|r| *r < self.sys.apps.len());
                self.sys.apps_menu_hot = None;
                self.push_controls();
            }
            ControlHit::Row(i) if matches!(self.page, Page::Output | Page::Input) => {
                let list = if self.page == Page::Output {
                    &mut self.sys.mixer.outputs
                } else {
                    &mut self.sys.mixer.inputs
                };
                let Some(id) = list.get(i).filter(|d| !d.default).map(|d| d.id.clone()) else {
                    return;
                };
                // Shown at once; the list read back afterwards confirms it.
                for (n, device) in list.iter_mut().enumerate() {
                    device.default = n == i;
                }
                self.sys.note.clear();
                if let Some(system) = &self.system {
                    system.set_default_sound_device(&id);
                }
                self.push_controls();
            }
            ControlHit::Mic => {
                if let Some(muted) = &mut self.sys.mic {
                    *muted = !*muted;
                    if let Some(system) = &self.system {
                        system.set_mic_mute(*muted);
                    }
                    self.push_controls();
                }
            }
            ControlHit::AppMute(i) => {
                if let Some(app) = self.sys.mixer.apps.get_mut(i) {
                    app.muted = !app.muted;
                    if let Some(system) = &self.system {
                        system.set_app_muted(&app.name, app.muted);
                    }
                    self.push_controls();
                }
            }
            // A level acts on the press, not the release.
            ControlHit::Level(..) | ControlHit::Seek(..) => {}
            ControlHit::Month(delta) => {
                let (year, month) = self.cal_month;
                self.cal_month = island_core::calendar::shift(year, month, delta);
                self.push_controls();
            }
            ControlHit::TimerPage => self.set_page(Page::Timer),
            ControlHit::TimerKey(i) => {
                let now = self.now();
                match i {
                    0..=2 => self.timer.add(f64::from(TIMER_ADDS[i]) * 60.0, now),
                    3 => self.timer.press(now),
                    4 => self.timer.add(-60.0, now),
                    _ => self.timer.clear(),
                }
                self.sync_clockwork();
            }
            ControlHit::WatchKey(i) => {
                if i == 0 {
                    let now = self.now();
                    self.watch.press(now);
                } else {
                    self.watch.reset();
                }
                self.sync_clockwork();
            }
            ControlHit::Today => {
                let (year, month, _) = local_today();
                self.cal_month = (year, month);
                self.push_controls();
            }
            ControlHit::Awake => self.set_awake(!self.sys.awake),
            ControlHit::Lock => {
                self.close_panel();
                // "Because the function executes asynchronously, a nonzero
                // return value indicates that the operation has been
                // initiated": it does not wait.
                // <https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-lockworkstation>
                // SAFETY: no arguments.
                let _ = unsafe { LockWorkStation() };
            }
            ControlHit::Snip => {
                self.close_panel();
                // <https://learn.microsoft.com/windows/apps/develop/launch/launch-snipping-tool>
                open_uri("ms-screenclip://capture/image?rectangle&user-agent=CrestIsland");
            }
            ControlHit::Settings => {
                self.close_panel();
                open_uri("ms-settings:");
            }
            ControlHit::PowerMode(mode) => {
                if let Some(quick) = &mut self.sys.quick {
                    quick.power_mode = Some(mode as u8);
                    self.sys.note.clear();
                    if let Some(system) = &self.system {
                        system.set_power_mode(mode as u8);
                    }
                    self.push_controls();
                }
            }
            // Sleep, restart, shut down: the first click arms the button
            // ("Confirm"), the second one acts.
            ControlHit::Power(action) => {
                if self.sys.power_armed != Some(action) {
                    self.sys.power_armed = Some(action);
                    self.push_controls();
                    return;
                }
                self.sys.power_armed = None;
                self.close_panel();
                power_action(action);
            }
            ControlHit::Row(i) if self.page == Page::Battery => {
                self.close_panel();
                open_uri(if i == 0 {
                    "ms-settings:batterysaver"
                } else {
                    "ms-settings:batterysaver-usagedetails"
                });
            }
            // The hotspot is the one quick setting Windows lets an app
            // switch: show the new state at once, then the real one.
            ControlHit::Quick(Quick::Hotspot) => {
                if let Some(quick) = &mut self.sys.quick {
                    let on = match quick.hotspot {
                        RadioState::On => false,
                        RadioState::Off => true,
                        RadioState::Unavailable => {
                            self.close_panel();
                            open_uri("ms-settings:network-mobilehotspot");
                            return;
                        }
                    };
                    quick.hotspot = if on { RadioState::On } else { RadioState::Off };
                    self.sys.note.clear();
                    if let Some(system) = &self.system {
                        system.set_hotspot(on);
                    }
                    self.push_controls();
                }
            }
            // The rest have no API: each opens Windows' own page or panel.
            ControlHit::Quick(quick) => {
                self.close_panel();
                open_quick(quick);
            }
            // "Clear all": only when there is something to clear.
            ControlHit::Switch if self.page == Page::Notifications => {
                if let Some(Notices::List(list)) = &mut self.sys.notices {
                    if !list.is_empty() {
                        list.clear();
                        self.notice_scroll = 0;
                        if let Some(system) = &self.system {
                            system.clear_notices();
                        }
                        self.push_status();
                        self.push_controls();
                    }
                }
            }
            // A notification: bring up the app it came from. Windows has no
            // API for acting on another app's notification itself.
            ControlHit::Row(i) if self.page == Page::Notifications => {
                let id = match &self.sys.notices {
                    Some(Notices::List(list)) => list
                        .get(self.notice_scroll + i)
                        .map(|n| n.app_id.clone())
                        .filter(|id| !id.is_empty()),
                    _ => None,
                };
                let title = match &self.sys.notices {
                    Some(Notices::List(list)) => list
                        .get(self.notice_scroll + i)
                        .map(|n| n.title.clone())
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                if id.is_some() || looks_like_file(&title) {
                    self.close_panel();
                    open_notice(title, id);
                }
            }
            ControlHit::Dismiss(i) => {
                let i = self.notice_scroll + i;
                if let Some(Notices::List(list)) = &mut self.sys.notices {
                    if i < list.len() {
                        let id = list.remove(i).id;
                        self.notice_scroll = self
                            .notice_scroll
                            .min(list.len().saturating_sub(MAX_NOTICES));
                        if let Some(system) = &self.system {
                            system.dismiss_notice(id);
                        }
                        self.push_status();
                        self.push_controls();
                    }
                }
            }
            // Only these two pages have a radio switch: never guess one.
            ControlHit::Switch if matches!(self.page, Page::Wifi | Page::Bluetooth) => {
                self.toggle_radio(usize::from(self.page == Page::Bluetooth))
            }
            ControlHit::Switch => {}
            // A paired audio device: its button connects or disconnects it;
            // the row itself only connects (a stray click must not cut the
            // sound off). Other devices have nothing to ask.
            ControlHit::Row(i) | ControlHit::Disconnect(i)
                if self.page == Page::Bluetooth && i < MAX_ROWS =>
            {
                let button = matches!(hit, ControlHit::Disconnect(_));
                let Some(device) = self.sys.devices.get(i).filter(|d| d.audio).cloned() else {
                    return;
                };
                if device.connected && !button {
                    return;
                }
                if let Some(system) = &self.system {
                    system.switch_device(&device, !device.connected);
                }
                let word = if device.connected {
                    "Disconnecting\u{2026}"
                } else {
                    "Connecting\u{2026}"
                };
                self.sys.note.clear();
                self.sys.bt_busy = Some((device.name.clone(), word));
                self.push_controls();
            }
            ControlHit::Row(i) if self.page == Page::Wifi && i < MAX_ROWS => {
                let Some(Networks::List(list)) = &self.sys.networks else {
                    return;
                };
                let Some(network) = list.get(i).cloned() else {
                    return;
                };
                if network.connected || self.sys.wifi_busy.is_some() {
                    return;
                }
                let joining = Some((network.name.clone(), "Connecting\u{2026}"));
                match &network.profile {
                    Some(profile) => {
                        if let Some(system) = &self.system {
                            system.connect_wifi(profile);
                        }
                        self.sys.note.clear();
                        self.sys.wifi_busy = joining;
                        self.push_controls();
                    }
                    // New to this PC and it wants a password: ask for it.
                    None if network.lock.asks_key() => self.begin_key(network),
                    // New and open: join it.
                    None if network.lock.joinable() => {
                        if let Some(system) = &self.system {
                            system.join_wifi(&network, None);
                        }
                        self.sys.note.clear();
                        self.sys.wifi_busy = joining;
                        self.push_controls();
                    }
                    // A sign-in of its own (work or school networks):
                    // Windows' own network list handles those.
                    None => open_uri("ms-availablenetworks:"),
                }
            }
            ControlHit::Disconnect(i) => {
                let connected = matches!(
                    &self.sys.networks,
                    Some(Networks::List(list)) if list.get(i).is_some_and(|n| n.connected)
                );
                if connected {
                    if self.sys.wifi_busy.is_some() {
                        return;
                    }
                    if let Some(system) = &self.system {
                        system.disconnect_wifi();
                    }
                    self.sys.note.clear();
                    self.sys.wifi_busy = match &self.sys.networks {
                        Some(Networks::List(list)) => list
                            .get(i)
                            .map(|n| (n.name.clone(), "Disconnecting\u{2026}")),
                        _ => None,
                    };
                    self.push_controls();
                } else {
                    self.control_clicked(ControlHit::Row(i));
                }
            }
            // Windows offers no way to connect a paired device from an app.
            ControlHit::Row(_) => {}
            ControlHit::Footer => open_uri(match self.page {
                Page::Wifi
                    if self.sys.wifi_limited
                        || self.sys.networks == Some(Networks::NeedsLocation) =>
                {
                    "ms-settings:privacy-location"
                }
                Page::Wifi | Page::WifiKey => "ms-settings:network-wifi",
                Page::Notifications => "ms-settings:notifications",
                Page::Calendar => "ms-settings:dateandtime",
                Page::Sound | Page::Output | Page::Input => "ms-settings:sound",
                Page::Battery => "ms-settings:powersleep",
                Page::Apps => "taskmgr.exe",
                _ => "ms-settings:bluetooth",
            }),
            ControlHit::Track(..) => {}
        }
    }

    /// Open the password page for a network and take the keyboard: the one
    /// time a drop-down does (it gives it back when the page is left).
    fn begin_key(&mut self, network: Network) {
        let Some(hwnd) = self
            .monitors
            .iter()
            .find(|m| m.control.visible)
            .map(|m| m.control.hwnd)
        else {
            return;
        };
        // SAFETY: plain query.
        let back_to = unsafe { GetForegroundWindow() };
        self.sys.key = Some(KeyEntry {
            network,
            text: String::new(),
            show: false,
            busy: false,
            error: String::new(),
            back_to,
        });
        self.set_page(Page::WifiKey);
        // The page must not close because the pointer wandered off while
        // the user types.
        let now = self.now();
        self.signal(InteractionEvent::PinControl(true), now);
        // SAFETY: our own window. Allowed because this process has just
        // received the click ("the calling process received the last input
        // event", SetForegroundWindow documentation).
        unsafe {
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
        }
        self.push_controls();
    }

    /// Leave the password page's state behind: the typed text is wiped,
    /// the drop-down follows the pointer again and the keyboard goes back
    /// to the window that had it. Does nothing when the page is not open.
    fn end_key(&mut self) {
        let Some(mut key) = self.sys.key.take() else {
            return;
        };
        wipe(&mut key.text);
        let ours = |hwnd: HWND| self.monitors.iter().any(|m| m.control.hwnd == hwnd);
        // SAFETY: plain query and a request Windows may refuse.
        unsafe {
            if ours(GetForegroundWindow()) && !key.back_to.is_invalid() {
                let _ = SetForegroundWindow(key.back_to);
            }
        }
        let now = self.now();
        self.signal(InteractionEvent::PinControl(false), now);
    }

    /// A character typed into the password page (`WM_CHAR`).
    fn key_char(&mut self, code: u32) {
        let Some(key) = &mut self.sys.key else {
            return;
        };
        match code {
            // Escape: back to the list.
            27 => return self.set_page(Page::Wifi),
            // Enter.
            13 => return self.key_submit(),
            _ if key.busy => return,
            // Backspace; with Ctrl (127) the whole field.
            8 => {
                key.text.pop();
            }
            127 => wipe(&mut key.text),
            // Ctrl+V.
            22 => {
                let mut pasted = clipboard_text();
                let room = KEY_MAX.saturating_sub(key.text.chars().count());
                key.text.extend(
                    pasted
                        .chars()
                        .filter(|c| (' '..='~').contains(c))
                        .take(room),
                );
                wipe(&mut pasted);
            }
            // Passwords are printable ASCII (the profile schema's rule).
            32..=126 if key.text.chars().count() < KEY_MAX => {
                key.text.push(char::from(code as u8));
            }
            _ => return,
        }
        key.error.clear();
        self.push_controls();
    }

    /// "Connect" on the password page: hand the network and what was typed
    /// to Windows.
    fn key_submit(&mut self) {
        let Some(key) = &mut self.sys.key else {
            return;
        };
        if key.busy {
            return;
        }
        if !key.network.lock.key_fits(&key.text) {
            key.error = "A password has 8 to 63 characters".into();
            return self.push_controls();
        }
        key.busy = true;
        key.error.clear();
        self.sys.wifi_busy = Some((key.network.name.clone(), "Connecting\u{2026}"));
        if let Some(system) = &self.system {
            system.join_wifi(&key.network, Some(key.text.clone()));
        }
        self.push_controls();
    }

    /// A drop-down window is no longer the active one: typing would go
    /// elsewhere, so the password page goes back to the list.
    fn key_lost(&mut self) {
        if self.sys.key.is_none() {
            return;
        }
        // SAFETY: plain query.
        let front = unsafe { GetForegroundWindow() };
        if !self.monitors.iter().any(|m| m.control.hwnd == front) {
            self.set_page(Page::Wifi);
        }
    }

    /// Close the open drop-down after an action in it.
    fn close_panel(&mut self) {
        // A pinned drop-down does not close: let go of the password page.
        self.end_key();
        let now = self.now();
        self.signal(InteractionEvent::Close, now);
    }

    /// Hold the PC and its display awake, or stop. The request belongs to
    /// this (the UI) thread and is cleared with `ES_CONTINUOUS` alone; it
    /// "cannot be used to prevent the user from putting the computer to sleep".
    /// <https://learn.microsoft.com/windows/win32/api/winbase/nf-winbase-setthreadexecutionstate>
    fn set_awake(&mut self, on: bool) {
        let flags = if on {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        // SAFETY: plain call; returns the previous state, or 0 on failure.
        let ok = unsafe { SetThreadExecutionState(flags) }.0 != 0;
        if ok {
            self.sys.awake = on;
        }
        self.push_controls();
    }

    fn push_controls(&mut self) {
        let view = self.control_view();
        let held = self.dragging.map(|d| d.0);
        self.each_control("controls", |c, t| c.set_state(&view, held, t));
    }

    fn push_all(&mut self) {
        self.push_media();
        self.push_status();
        self.push_controls();
    }

    fn signal(&mut self, ev: InteractionEvent, now: f64) {
        let out = self.interaction.handle(ev, now);
        self.apply(out, now);
    }

    /// Drain what the background integrations reported.
    fn on_system(&mut self) {
        let mut events = Vec::new();
        if let Some(system) = &self.system {
            while let Some(e) = system.poll() {
                events.push(e);
            }
        }
        if events.is_empty() {
            return;
        }
        let now = self.now();
        let (mut media, mut status, mut controls) = (false, false, false);
        for event in events {
            match event {
                Event::Volume(v) => {
                    let changed = match (v, self.sys.volume) {
                        (Some(a), Some(b)) => {
                            (a.level - b.level).abs() > 0.004 || a.muted != b.muted
                        }
                        (None, None) => false,
                        _ => true,
                    };
                    // Volume changed from outside (keys, another app): bring
                    // the volume chip out for a moment.
                    let announce = self.sys.volume_seen
                        && changed
                        && v.is_some_and(|v| !v.own)
                        && self.dragging.is_none()
                        && !self.fixed
                        && self.interaction.panel() != Panel::Control;
                    self.sys.volume = v;
                    self.sys.volume_seen = true;
                    (status, controls) = (true, true);
                    if announce {
                        self.push_status();
                        self.signal(InteractionEvent::Second, now);
                    }
                }
                Event::Battery(b) => {
                    self.sys.battery = Some(b);
                    (status, controls) = (true, true);
                }
                Event::Radio(kind, state) => {
                    self.sys.radios[usize::from(kind == RadioKind::Bluetooth)] = state;
                    controls = true;
                    if kind == RadioKind::Wifi {
                        self.sys.networks = None;
                        if self.page == Page::Wifi {
                            self.scan_wifi();
                        }
                    }
                }
                Event::RadioFailed(kind, why) => {
                    let name = if kind == RadioKind::Wifi {
                        "Wi-Fi"
                    } else {
                        "Bluetooth"
                    };
                    self.sys.note = format!("{name}: {why}");
                    controls = true;
                }
                Event::Brightness(b) => {
                    self.sys.brightness = b;
                    controls = true;
                }
                Event::BrightnessFailed(why) => {
                    self.sys.note = format!("Brightness: {why}");
                    controls = true;
                }
                Event::Media(m) => {
                    // The media session lives in the control center's
                    // tile only: the bar has no media chip (user's choice).
                    self.sys.media = m;
                    media = true;
                }
                Event::MediaFailed(why) => {
                    self.sys.note = format!("Media: {why}");
                    (media, controls) = (true, true);
                }
                Event::WifiName(name) => {
                    self.sys.wifi_name = name;
                    self.sys.note.clear();
                    // Leaving a network ends here; joining one ends with
                    // Windows' own word on it (`WifiJoined`, `WifiFailed`).
                    if self
                        .sys
                        .wifi_busy
                        .as_ref()
                        .is_some_and(|b| b.1.starts_with('D'))
                    {
                        self.sys.wifi_busy = None;
                    }
                    controls = true;
                    // The list marks the connected network: refresh it.
                    if self.page == Page::Wifi {
                        self.scan_wifi();
                    }
                }
                Event::Networks(list) => {
                    self.sys.networks = Some(list);
                    controls = true;
                }
                Event::WifiLimited(on) => {
                    self.sys.wifi_limited = on;
                    controls = true;
                }
                Event::WifiScanning(on) => {
                    self.sys.wifi_scanning = on;
                    controls = true;
                }
                Event::WifiJoined => {
                    self.sys.note.clear();
                    self.sys.wifi_busy = None;
                    if self.sys.key.as_ref().is_some_and(|k| k.busy) {
                        self.set_page(Page::Wifi);
                    }
                    controls = true;
                }
                Event::WifiFailed(why) => {
                    self.sys.wifi_busy = None;
                    match &mut self.sys.key {
                        // The password page says it under the field.
                        Some(key) if key.busy => {
                            key.busy = false;
                            key.error = why.into();
                        }
                        _ => self.sys.note = why.into(),
                    }
                    controls = true;
                }
                Event::DeviceFailed(why) => {
                    self.sys.bt_busy = None;
                    self.sys.note = why.into();
                    self.push_controls();
                }
                Event::Devices(list) => {
                    // The answer to a "Connecting..." is the list itself.
                    if self.sys.devices != list {
                        self.sys.bt_busy = None;
                        if self.page == Page::Bluetooth {
                            self.sys.note.clear();
                        }
                    }
                    self.sys.devices = list;
                    controls = true;
                }
                Event::Mic(mic) => {
                    self.sys.mic = mic;
                    controls = true;
                }
                Event::SoundFailed(why) | Event::QuickFailed(why) => {
                    self.sys.note = why.to_owned();
                    controls = true;
                }
                Event::Quick(quick) => {
                    self.sys.quick = Some(quick);
                    controls = true;
                }
                Event::Apps(apps) => {
                    self.sys.apps = apps;
                    self.sys.apps_armed = None;
                    let most = self.sys.apps.len().saturating_sub(MAX_ROWS);
                    self.sys.apps_scroll = self.sys.apps_scroll.min(most);
                    controls = true;
                }
                Event::AppsFailed(why) => {
                    self.sys.note = why.to_owned();
                    controls = true;
                }
                Event::Mixer(mixer) => {
                    // Not while a level is being dragged: it would jump back.
                    if self.knob.is_none() {
                        self.sys.mixer = mixer;
                        controls = true;
                    }
                }
                Event::Notices(notices) => {
                    if let Notices::List(list) = &notices {
                        self.notice_scroll = self
                            .notice_scroll
                            .min(list.len().saturating_sub(MAX_NOTICES));
                    }
                    self.sys.notices = Some(notices);
                    controls = true;
                }
            }
        }
        if media {
            self.push_media();
            self.sync_media_timer();
            controls = true;
        }
        if status || controls {
            self.push_status();
        }
        if controls {
            self.push_controls();
        }
        self.reschedule(now);
    }

    /// The position in the open media panel advances once a second; nothing
    /// is drawn for it while the panel is closed.
    fn sync_media_timer(&mut self) {
        // The media tile's progress line moves while the control center's
        // main page is open; nothing ticks when no page shows it.
        let shown = self.interaction.panel() == Panel::Activity
            || (self.page == Page::Main && self.monitors.iter().any(|m| m.control.visible));
        let wanted = shown && self.sys.media.as_ref().is_some_and(|m| m.playing);
        if wanted == self.media_timer {
            return;
        }
        self.media_timer = wanted;
        // SAFETY: timer on our own window.
        unsafe {
            if wanted {
                SetTimer(Some(self.hwnd), TIMER_MEDIA, 1000, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_MEDIA);
            }
        }
    }

    /// A Sound page level is being dragged to `value`: show it at once and
    /// ask Windows.
    fn knob_to(&mut self, knob: Knob, value: f32) {
        let Some(system) = &self.system else { return };
        match knob {
            Knob::Mic => {
                if self.sys.mic.is_none() {
                    return;
                }
                self.sys.mixer.mic_level = Some(value);
                system.set_mic_level(value);
            }
            Knob::App(i) => {
                let Some(app) = self.sys.mixer.apps.get_mut(i) else {
                    return;
                };
                if app.muted {
                    app.muted = false;
                    system.set_app_muted(&app.name, false);
                }
                app.level = value;
                system.set_app_volume(&app.name, value);
            }
        }
        self.push_controls();
    }

    /// A slider is being dragged to `value`: show it at once and ask Windows.
    fn drag_to(&mut self, slider: Slider, value: f32) {
        self.each_control("slider", |c, t| c.set_slider(slider, value, false, t));
        let Some(system) = &self.system else { return };
        match slider {
            Slider::Volume => {
                if let Some(v) = &mut self.sys.volume {
                    if v.muted {
                        system.set_muted(false);
                        v.muted = false;
                    }
                    v.level = value;
                }
                system.set_volume(value);
                if self.page == Page::Sound {
                    self.push_controls();
                }
            }
            Slider::Brightness => {
                let percent = (value * 100.0).round() as u8;
                if self.sys.brightness != Some(percent) {
                    self.sys.brightness = Some(percent);
                    system.set_brightness(percent);
                }
            }
        }
    }

    /// Flip a radio: show the new state at once, then Windows confirms it or
    /// the reason it refused is shown and the toggle goes back.
    fn toggle_radio(&mut self, index: usize) {
        let kind = if index == 0 {
            RadioKind::Wifi
        } else {
            RadioKind::Bluetooth
        };
        let on = match self.sys.radios[index] {
            RadioState::On => false,
            RadioState::Off => true,
            RadioState::Unavailable => return,
        };
        self.sys.radios[index] = if on { RadioState::On } else { RadioState::Off };
        self.sys.note.clear();
        if let Some(system) = &self.system {
            system.set_radio(kind, on);
        }
        self.push_controls();
    }

    fn toggle_mute(&mut self) {
        let Some(v) = &mut self.sys.volume else {
            return;
        };
        v.muted = !v.muted;
        let muted = v.muted;
        if let Some(system) = &self.system {
            system.set_muted(muted);
        }
        self.push_status();
        self.push_controls();
    }

    /// Mouse movement anywhere, without hooks or polling, only while a panel
    /// is open: a click-through window gets no mouse messages of its own.
    /// <https://learn.microsoft.com/windows/win32/api/winuser/ns-winuser-rawinputdevice>
    fn set_raw_input(&mut self, on: bool) {
        if self.raw_input == on {
            return;
        }
        let device = if on {
            RAWINPUTDEVICE {
                usUsagePage: 1,
                usUsage: 2,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: self.hwnd,
            }
        } else {
            RAWINPUTDEVICE {
                usUsagePage: 1,
                usUsage: 2,
                dwFlags: RIDEV_REMOVE,
                hwndTarget: HWND::default(),
            }
        };
        // SAFETY: one correctly sized device entry.
        let r = unsafe {
            RegisterRawInputDevices(&[device], std::mem::size_of::<RAWINPUTDEVICE>() as u32)
        };
        match r {
            Ok(()) => self.raw_input = on,
            Err(e) => eprintln!("crest-island: raw input: {e}"),
        }
    }

    fn reschedule(&mut self, now: f64) {
        // SAFETY: timers on our own window.
        unsafe {
            match self.interaction.deadline() {
                Some(t) => {
                    let ms = ((t - now) * 1000.0).ceil().max(1.0) as u32;
                    SetTimer(Some(self.hwnd), TIMER_DEADLINE, ms, None);
                }
                None => {
                    let _ = KillTimer(Some(self.hwnd), TIMER_DEADLINE);
                }
            }
            if now < self.anim_until && !self.anim_timer {
                self.anim_timer = true;
                SetTimer(Some(self.hwnd), TIMER_ANIM, 15, None);
            }
        }
    }

    fn on_anim_tick(&mut self) {
        let now = self.now();
        self.pointer_update();
        if now >= self.anim_until {
            self.anim_timer = false;
            // SAFETY: timer on our own window.
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
            }
            self.close_idle_popups();
            // SAFETY: timer on our own window; set again, it starts over.
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_REST, REST_AFTER_MS, None);
            }
            if self.stress.is_none() {
                self.frames.set_active(false);
            }
            if let Some(lab) = &self.lab {
                lab.refresh_stats(&self.frames);
            }
        }
    }

    fn on_mouse_move(&mut self, hwnd: HWND) {
        if self.tracking != Some(hwnd.0 as isize) {
            let mut t = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: t is a valid, correctly sized struct.
            if unsafe { TrackMouseEvent(&mut t) }.is_ok() {
                self.tracking = Some(hwnd.0 as isize);
            }
        }
        self.pointer_update();
    }

    fn on_mouse_leave(&mut self, hwnd: HWND) {
        if self.tracking == Some(hwnd.0 as isize) {
            self.tracking = None;
        }
        self.pointer_update();
    }

    fn on_mouse_down(&mut self, hwnd: HWND, l: LPARAM) {
        let now = self.now();
        let found = self
            .monitors
            .iter()
            .position(|m| m.bar == hwnd || m.panel.hwnd == hwnd || m.control.hwnd == hwnd);
        if let Some(i) = found {
            if self.monitors[i].bar == hwnd {
                self.active = i;
            }
            if let Some(log) = &mut self.click_log {
                // The click's own coordinates, not wherever the pointer is now.
                let m = &self.monitors[i];
                let origin = if m.bar == hwnd {
                    &m.bar_rect
                } else if m.panel.hwnd == hwnd {
                    &m.panel.rect
                } else {
                    &m.control.rect
                };
                let x = (l.0 & 0xFFFF) as i16 as i32 + origin.left;
                let y = ((l.0 >> 16) & 0xFFFF) as i16 as i32 + origin.top;
                let _ = writeln!(log, "{x},{y}");
                let _ = log.flush();
            }
        }
        // SAFETY: capture on our own window so the release always arrives.
        unsafe {
            SetCapture(hwnd);
        }
        self.pointer_update();
        if let Some(i) = self.hot_button {
            self.pressed_button = Some(i);
            self.each_panel("button", |p, t| p.set_button(i, true, true, t));
        }
        if let (Hit::ControlPanel, Some(i), false) = (self.last_hit, found, self.inert) {
            let (x, y) = self.control_point(i);
            match self.hit_at(x, y) {
                Some(ControlHit::Track(slider, value)) => {
                    let live = match slider {
                        Slider::Volume => self.sys.volume.is_some(),
                        Slider::Brightness => self.sys.brightness.is_some(),
                    };
                    if live {
                        self.dragging = Some((slider, i));
                        self.drag_to(slider, value);
                    }
                }
                Some(ControlHit::Level(knob, value)) => {
                    self.knob = Some((knob, i));
                    self.knob_to(knob, value);
                }
                // Like a level, the progress line acts on the press.
                Some(ControlHit::Seek(part)) => self.seek_to(part),
                other => self.pressed_control = other,
            }
            let tile = self.pressed_control.and_then(ControlHit::tile);
            self.each_control("press", |c, t| c.press(tile, t));
        }
        self.bar_press = match (self.last_hit, found) {
            (Hit::Control, Some(i)) if !self.inert => Some(self.bar_page(i)),
            // The timer's chip opens the timer page.
            (Hit::Main, Some(_)) if !self.inert && !self.fixed => Some(Page::Timer),
            _ => None,
        };
        if !self.inert {
            let out = self.interaction.handle(InteractionEvent::Down, now);
            self.apply(out, now);
        }
        self.reschedule(now);
    }

    fn on_mouse_up(&mut self) {
        let now = self.now();
        // SAFETY: releasing our own capture.
        unsafe {
            let _ = ReleaseCapture();
        }
        if let Some(i) = self.pressed_button.take() {
            let still_over = self.hot_button == Some(i);
            self.each_panel("button", |p, t| p.set_button(i, still_over, false, t));
            if still_over {
                self.media_button(i);
            }
        }
        let was_dragging = self.dragging.take();
        if self.knob.take().is_some() {
            // Confirm what Windows now has.
            if let Some(system) = &self.system {
                system.refresh_mixer();
            }
        }
        if let Some(pressed) = self.pressed_control.take() {
            self.each_control("press", |c, t| c.press(None, t));
            // It acts only if the release landed on the same control.
            let landed = self
                .monitors
                .iter()
                .position(|m| m.control.visible)
                .filter(|_| self.last_hit == Hit::ControlPanel)
                .and_then(|i| {
                    let (x, y) = self.control_point(i);
                    self.hit_at(x, y)
                });
            if landed == Some(pressed) {
                self.control_clicked(pressed);
            }
        }
        if was_dragging.is_some() {
            self.push_status();
            self.push_controls();
        }
        if !self.inert {
            // The bell while the controls are showing (or the button while
            // the notifications are): change page, do not close.
            let bar_press = self.bar_press.take();
            let on_item = matches!(self.last_hit, Hit::Control)
                || (self.last_hit == Hit::Main && bar_press == Some(Page::Timer));
            let open = self.interaction.panel() == Panel::Control;
            // Decide the page and the place before anything shows, so the
            // drop-down opens where it belongs, already on its page.
            if let (Some(page), true) = (bar_press, on_item) {
                let active = self.active.min(self.monitors.len().saturating_sub(1));
                if let Some(m) = self.monitors.get_mut(active) {
                    m.control_anchor = m.page_zone(page).map(|(l, r)| (l + r) * 0.5);
                }
                if !open {
                    self.set_page(page);
                }
            } else if !open {
                // Opened some other way (the volume chip): the main page.
                self.set_page(Page::Main);
            }
            let ev = match bar_press {
                Some(page) if open && page != self.page && on_item => InteractionEvent::CancelPress,
                _ => InteractionEvent::Up,
            };
            let out = self.interaction.handle(ev, now);
            self.apply(out, now);
            if let Some(page) = bar_press {
                if self.interaction.panel() == Panel::Control && on_item {
                    // Already open on another item: glide under this one,
                    // and the pages follow the same way.
                    let active = self.active.min(self.monitors.len().saturating_sub(1));
                    if let Some(m) = self.monitors.get_mut(active) {
                        if open && m.control.visible {
                            m.place(Panel::Control);
                        }
                    }
                    self.set_page(page);
                }
            }
        }
        self.pointer_update();
    }

    /// Show a mode regardless of the pointer (lab buttons, tests, stress).
    pub fn goto(&mut self, mode: Mode) {
        use InteractionEvent as E;
        for m in &mut self.monitors {
            m.control_anchor = None;
        }
        if self.interaction.panel() != Panel::Control {
            self.set_page(Page::Main);
        }
        let now = self.now();
        let events = match mode {
            Mode::Expanded => vec![E::PinControl(false), E::Pin(true)],
            Mode::Control => vec![E::Pin(false), E::PinControl(true)],
            Mode::Peek => vec![E::Pin(false), E::PinControl(false), E::Peek],
            base => vec![
                E::EndPeek,
                E::EndSecond,
                E::SetBase(base),
                E::Pin(false),
                E::PinControl(false),
            ],
        };
        for ev in events {
            self.signal(ev, now);
        }
        self.reschedule(now);
    }

    /// Play the last transition again: step back, then forward.
    pub fn replay(&mut self) {
        let (from, to) = (self.prev_mode, self.shown_mode);
        if from == to {
            return;
        }
        self.goto(from);
        self.replay_to = Some(to);
        let wait = ((self.anim_until - self.now()).max(0.0) + 0.15) * 1000.0;
        // SAFETY: timer on our own window.
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_REPLAY, wait as u32, None);
        }
    }

    pub fn set_trigger(&mut self, trigger: ExpandTrigger) {
        self.trigger = trigger;
        let now = self.now();
        let out = self
            .interaction
            .handle(InteractionEvent::SetTrigger(trigger), now);
        self.apply(out, now);
        self.reschedule(now);
    }

    pub fn set_stress(&mut self, on: bool) {
        if on == self.stress.is_some() {
            return;
        }
        if on {
            self.frames.reset();
            self.stress = Some(Stress {
                rng: Rng(0x9E37_79B9_7F4A_7C15),
                until: None,
                report: None,
                start_memory: memory_usage(),
            });
            self.frames.set_active(true);
            // SAFETY: timer on our own window.
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_STRESS, 50, None);
            }
        } else {
            self.stress = None;
            // SAFETY: timer on our own window.
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_STRESS);
            }
        }
    }

    fn on_stress_tick(&mut self) {
        let now = self.now();
        let Some(stress) = &mut self.stress else {
            return;
        };
        if stress.until.is_some_and(|t| now >= t) {
            self.finish_stress();
            return;
        }
        let mode = Mode::ALL[stress.rng.range(0, Mode::ALL.len() as u64) as usize];
        // Mostly rapid interruptions, sometimes long enough to settle.
        let next = if stress.rng.range(0, 10) < 7 {
            stress.rng.range(20, 220)
        } else {
            stress.rng.range(300, 900)
        };
        // SAFETY: timer on our own window.
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_STRESS, next as u32, None);
        }
        self.goto(mode);
    }

    fn finish_stress(&mut self) {
        let Some(stress) = self.stress.take() else {
            return;
        };
        self.frames.set_active(false);
        let stats = self.frames.snapshot();
        let (ws, private) = memory_usage();
        let text = format!(
            "stress report\n\
             duration_s: {:.1}\ntransitions: {}\nmonitors: {}\n\
             dwm_refresh_ms: {:.3}\ndwm_intervals: {}\ndwm_avg_ms: {:.3}\ndwm_max_ms: {:.3}\n\
             dwm_late_intervals (>1.5x refresh): {}\n\
             working_set_start_mb: {:.1}\nworking_set_end_mb: {:.1}\n\
             private_start_mb: {:.1}\nprivate_end_mb: {:.1}\n\
             liquid_outline: {}\ndevice: {:?}\n",
            self.now(),
            self.transitions,
            self.monitors.len(),
            stats.refresh_ms,
            stats.count,
            stats.average_ms(),
            stats.max_ms,
            stats.late,
            stress.start_memory.0 as f64 / 1048576.0,
            ws as f64 / 1048576.0,
            stress.start_memory.1 as f64 / 1048576.0,
            private as f64 / 1048576.0,
            self.is_liquid(),
            self.device_kind(),
        );
        // SAFETY: timer on our own window.
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_STRESS);
        }
        if let Some(path) = &stress.report {
            let _ = std::fs::write(path, text);
            // A timed run with a report is a batch job: exit when done.
            self.shutdown();
        }
    }

    fn on_cmd(&mut self, cmd: usize, value: isize) {
        if cmd == CMD_QUIT {
            write_took();
        }
        let t = std::time::Instant::now();
        self.on_cmd_inner(cmd, value);
        if tracing() {
            took(&format!("command {cmd} {value}, all of it"), t);
        }
    }

    fn on_cmd_inner(&mut self, cmd: usize, value: isize) {
        let t0 = std::time::Instant::now();
        match cmd {
            CMD_GOTO => self.goto(mode_from_index(value)),
            CMD_SLOW => self.tuning.time_scale = if value != 0 { 10.0 } else { 1.0 },
            CMD_REDUCED => self.tuning.reduced_motion = value != 0,
            CMD_TRIGGER => self.set_trigger(if value != 0 {
                ExpandTrigger::Click
            } else {
                ExpandTrigger::Hover
            }),
            CMD_QUIT => self.shutdown(),
            // Tests and screenshots: show a control center page (0 main,
            // 1 Wi-Fi, 2 Bluetooth) without the mouse.
            6 => {
                let page = match value {
                    1 => Page::Wifi,
                    2 => Page::Bluetooth,
                    3 => Page::Notifications,
                    4 => Page::Calendar,
                    5 => Page::Sound,
                    6 => Page::Battery,
                    7 => Page::Output,
                    8 => Page::Input,
                    9 => Page::Apps,
                    10 => Page::Timer,
                    _ => Page::Main,
                };
                // As a click on that page's bar item would.
                for m in &mut self.monitors {
                    m.control_anchor = m.page_zone(page).map(|(l, r)| (l + r) * 0.5);
                    if m.control.visible {
                        m.place(Panel::Control);
                    }
                }
                took("page command: placed", t0);
                self.set_page(page);
            }
            // Test instances only, and only with CREST_WIFI_TEST set, because
            // these change the PC's connection: 0 leaves the connected
            // network, 100 + n clicks row n of the Wi-Fi list.
            11 if self.test_instance && std::env::var_os("CREST_WIFI_TEST").is_some() => {
                let connected = match &self.sys.networks {
                    Some(Networks::List(list)) => list.iter().position(|n| n.connected),
                    _ => None,
                };
                match (value, connected) {
                    (0, Some(row)) => self.control_clicked(ControlHit::Disconnect(row)),
                    (v, _) if v >= 100 => self.control_clicked(ControlHit::Row((v - 100) as usize)),
                    _ => {}
                }
            }
            // Test instances only: open the password page for the first
            // network that would ask for one (12), type a character (13).
            // Nothing here presses "Connect".
            // Test instances only: a timer of `value` seconds, started (the
            // page's own buttons count in minutes).
            14 if self.test_instance => {
                let now = self.now();
                self.timer = island_core::Timer::default();
                self.timer.clear();
                self.timer.add(value as f64, now);
                self.timer.press(now);
                self.sync_clockwork();
            }
            12 if self.test_instance => {
                let found = match &self.sys.networks {
                    Some(Networks::List(list)) => list
                        .iter()
                        .find(|n| !n.connected && n.profile.is_none() && n.lock.asks_key())
                        .cloned(),
                    _ => None,
                };
                if let Some(network) = found {
                    self.begin_key(network);
                }
            }
            13 if self.test_instance && !matches!(value, 13) => self.key_char(value as u32),
            // Test instances only: a right click at a content point (as
            // command 7 takes it). It only opens or closes a row menu.
            10 if self.test_instance => {
                let (x, y) = ((value & 0xFFFF) as f32, ((value >> 16) & 0xFFFF) as f32);
                self.right_click_at(x + CONTROL::RIGHT - CONTROL::OPEN_WIDTH, y + CONTROL::TOP);
            }
            // Test instances only: press the control at a point of the open
            // page (x in the low word, y in the high word, DIPs from the
            // drop-down's top left), with no pointer involved. Controls
            // that would cut a connection, lock the PC, change the display
            // or remove notifications are refused here whatever is asked.
            7 if self.test_instance => {
                let (x, y) = ((value & 0xFFFF) as f32, ((value >> 16) & 0xFFFF) as f32);
                let hit = control_hit(
                    self.page,
                    x + CONTROL::RIGHT - CONTROL::OPEN_WIDTH,
                    y + CONTROL::TOP,
                );
                match hit {
                    None
                    | Some(
                        ControlHit::WifiToggle
                        | ControlHit::BluetoothToggle
                        | ControlHit::Switch
                        | ControlHit::Lock
                        | ControlHit::Snip
                        | ControlHit::Dismiss(_)
                        | ControlHit::Disconnect(_)
                        | ControlHit::Join
                        | ControlHit::Menu(_)
                        | ControlHit::Quick(Quick::Hotspot)
                        | ControlHit::Track(Slider::Brightness, _),
                    ) => {}
                    Some(ControlHit::Row(_))
                        if matches!(self.page, Page::Wifi | Page::Notifications | Page::Apps) => {}
                    // Arming a power button is harmless; the second press
                    // (which would act) is refused.
                    Some(ControlHit::Power(i)) if self.sys.power_armed == Some(i) => {}
                    Some(ControlHit::Track(slider, v)) => self.drag_to(slider, v),
                    Some(ControlHit::Level(knob, v)) => {
                        self.knob_to(knob, v);
                        if let Some(system) = &self.system {
                            system.refresh_mixer();
                        }
                    }
                    Some(ControlHit::Seek(part)) => self.seek_to(part),
                    Some(hit) => self.control_clicked(hit),
                }
            }
            _ => {}
        }
    }

    fn update_clock(&mut self) {
        let text = clock_text();
        for m in &self.monitors {
            diag("clock", m.scene.set_clock(&text));
        }
        // The calendar shows the time and today's date too.
        if self.page == Page::Calendar {
            self.push_controls();
        }
        // SAFETY: timer on our own window.
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_CLOCK, ms_to_next_minute(), None);
        }
    }

    /// Draw every surface again, replacing the graphics device first if it
    /// was lost.
    fn redraw_all(&mut self) -> Result<()> {
        let all = |ms: &[MonitorBar]| -> Result<()> {
            for m in ms {
                m.scene.redraw()?;
                m.panel_scene.redraw()?;
                m.control_scene.redraw()?;
            }
            Ok(())
        };
        match all(&self.monitors) {
            Err(e) if island_render::gfx::is_device_lost(&e) => {
                self.gfx.recreate_device()?;
                all(&self.monitors)
            }
            other => other,
        }
    }

    /// Throw the graphics device away and build a new one (lab button).
    pub fn recover_device(&mut self) -> Result<()> {
        self.gfx.recreate_device()?;
        self.redraw_all()
    }

    /// Monitors were added, removed, moved, resized or rescaled.
    fn sync_monitors(&mut self) {
        let found = monitors();
        let same = found.len() == self.monitors.len()
            && found.iter().zip(&self.monitors).all(|(a, b)| *a == b.info);
        if same {
            for m in &mut self.monitors {
                m.dock(true);
            }
            return;
        }
        // The set changed: rebuild. Scenes share the springs, so the new
        // bars come up in the current state.
        let view = self.interaction.view();
        for m in &mut self.monitors {
            m.destroy();
        }
        self.monitors.clear();
        self.set_raw_input(false);
        for info in found {
            match MonitorBar::create(&self.parts(), info, view) {
                Ok(m) => self.monitors.push(m),
                Err(e) => eprintln!(
                    "crest-island: bar for monitor at {},{}: {e}",
                    info.rect.left, info.rect.top
                ),
            }
        }
        self.active = 0;
        self.open_popups(view.panel);
        self.push_all();
    }

    /// Explorer restarted and has forgotten our appbars: register again.
    fn on_taskbar_created(&mut self) {
        appbar::forget_all();
        for m in &mut self.monitors {
            m.registered = false;
            m.dock(true);
        }
    }

    fn on_appbar(&mut self, hwnd: HWND, code: u32, value: isize) {
        let Some(m) = self.monitors.iter_mut().find(|m| m.bar == hwnd) else {
            return;
        };
        match code {
            ABN_POSCHANGED => m.dock(false),
            ABN_FULLSCREENAPP => m.set_fullscreen(value != 0),
            _ => {}
        }
    }

    /// Release the reserved space, close every window and end the message loop.
    fn shutdown(&mut self) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        self.set_raw_input(false);
        for m in &mut self.monitors {
            m.destroy();
        }
        appbar::remove_all();
        // SAFETY: plain post to our own thread.
        unsafe { PostQuitMessage(0) };
    }
}

extern "system" fn control_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            with_app(|app| match w.0 {
                TIMER_DEADLINE => {
                    let now = app.now();
                    let out = app.interaction.handle(InteractionEvent::Tick, now);
                    app.apply(out, now);
                    app.reschedule(now);
                }
                TIMER_ANIM => app.on_anim_tick(),
                TIMER_STRESS => app.on_stress_tick(),
                TIMER_REPLAY => {
                    // SAFETY: timer on our own window.
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_REPLAY);
                    }
                    if let Some(to) = app.replay_to.take() {
                        app.goto(to);
                    }
                }
                TIMER_CLOCK => {
                    app.update_clock();
                    // Should a charge notice ever be missed, the figure is
                    // at most a minute old: the bar is awake here anyway.
                    if let Some(system) = &app.system {
                        system.reread_battery();
                    }
                    // The minute's tick is the one moment a resting bar is
                    // awake anyway. Whatever came back into use since the
                    // last rest without any motion (a display plugged in, a
                    // notice from the system) is handed back here, so the
                    // rest holds for as long as the bar is left alone.
                    if !app.anim_timer
                        && app.interaction.panel() == Panel::None
                        && app.stress.is_none()
                    {
                        give_back_idle_memory();
                    }
                }
                TIMER_MEDIA => {
                    app.push_media();
                    if app.monitors.iter().any(|m| m.control.visible) {
                        app.push_controls();
                    }
                    // The page may have closed or changed since.
                    app.sync_media_timer();
                }
                TIMER_WORK => app.sync_clockwork(),
                TIMER_RING => app.ring(),
                TIMER_SPLASH => {
                    // SAFETY: one-shot timer on our own window.
                    unsafe {
                        let _ = KillTimer(Some(app.hwnd), TIMER_SPLASH);
                    }
                    app.splash = None;
                }
                TIMER_REST => {
                    // SAFETY: one-shot timer on our own window.
                    unsafe {
                        let _ = KillTimer(Some(app.hwnd), TIMER_REST);
                    }
                    if std::env::var_os("CREST_TRACE").is_some() {
                        eprintln!(
                            "trace  at rest   {:5.1} MB private",
                            memory_usage().1 as f64 / 1_048_576.0
                        );
                    }
                    // Only with nothing open and nothing moving: an open
                    // page is in use, and closing it starts this again.
                    if !app.anim_timer
                        && app.interaction.panel() == Panel::None
                        && app.stress.is_none()
                    {
                        give_back_idle_memory();
                    }
                }
                TIMER_POINTER => {
                    // SAFETY: one-shot timer on our own window.
                    unsafe {
                        let _ = KillTimer(Some(app.hwnd), TIMER_POINTER);
                    }
                    app.pointer_update();
                }
                _ => {}
            });
            return LRESULT(0);
        }
        WM_INPUT => {
            with_app(|app| {
                app.pointer_update();
                app.close_on_outside_click();
                // SAFETY: timer on our own window; re-arming replaces it.
                unsafe { SetTimer(Some(app.hwnd), TIMER_POINTER, POINTER_SETTLE_MS, None) };
            });
            // Fall through: DefWindowProc must see WM_INPUT to clean up.
        }
        WM_ISLAND_CMD => {
            with_app(|app| app.on_cmd(w.0, l.0));
            return LRESULT(0);
        }
        WM_ISLAND_SYSTEM => {
            with_app(|app| app.on_system());
            return LRESULT(0);
        }
        // Battery or power source changed.
        // <https://learn.microsoft.com/windows/win32/power/pbt-apmpowerstatuschange>
        WM_POWERBROADCAST => {
            with_app(|app| {
                if let Some(system) = &app.system {
                    system.refresh_battery();
                }
            });
        }
        WM_ISLAND_REDRAW => {
            with_app(|app| diag("redraw", app.redraw_all()));
            return LRESULT(0);
        }
        WM_DISPLAYCHANGE => {
            with_app(|app| app.sync_monitors());
            return LRESULT(0);
        }
        WM_TIMECHANGE => {
            with_app(|app| app.update_clock());
            return LRESULT(0);
        }
        WM_CLOSE | WM_ENDSESSION => {
            with_app(|app| app.shutdown());
            return LRESULT(0);
        }
        _ => {
            let created = TASKBAR_CREATED.load(Ordering::Relaxed);
            if created != 0 && msg == created {
                with_app(|app| app.on_taskbar_created());
                return LRESULT(0);
            }
        }
    }
    // SAFETY: forwarding the unmodified message.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

/// Messages shared by bar and panel windows. Returns `Some` when handled.
fn pointer_messages(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    match msg {
        // The wheel reaches the window under the pointer without focus
        // (Windows' "scroll inactive windows when hovering over them").
        WM_MOUSEWHEEL => {
            let delta = ((w.0 >> 16) & 0xFFFF) as u16 as i16;
            with_app(|app| app.on_wheel(i32::from(delta)));
            Some(LRESULT(0))
        }
        // Never take focus on click.
        WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
        WM_MOUSEMOVE => {
            with_app(|app| app.on_mouse_move(hwnd));
            Some(LRESULT(0))
        }
        WM_MOUSELEAVE => {
            with_app(|app| app.on_mouse_leave(hwnd));
            Some(LRESULT(0))
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            with_app(|app| app.on_mouse_down(hwnd, l));
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            with_app(|app| app.on_mouse_up());
            Some(LRESULT(0))
        }
        WM_RBUTTONUP => {
            with_app(|app| app.on_right_click(hwnd));
            Some(LRESULT(0))
        }
        _ => None,
    }
}

extern "system" fn bar_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if let Some(r) = pointer_messages(hwnd, msg, w, l) {
        return r;
    }
    match msg {
        WM_APPBAR => {
            with_app(|app| app.on_appbar(hwnd, w.0 as u32, l.0));
            return LRESULT(0);
        }
        // Both are required of every appbar window.
        WM_ACTIVATE => appbar::on_activate(hwnd, (w.0 & 0xFFFF) != 0),
        WM_WINDOWPOSCHANGED => appbar::on_window_pos_changed(hwnd),
        WM_DPICHANGED => {
            with_app(|app| app.sync_monitors());
            return LRESULT(0);
        }
        // "An application should always send ABM_REMOVE before destroying an
        // appbar." This also covers a bar destroyed by something else.
        WM_DESTROY => appbar::remove(hwnd),
        _ => {}
    }
    // SAFETY: forwarding the unmodified message.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

extern "system" fn panel_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if let Some(r) = pointer_messages(hwnd, msg, w, l) {
        return r;
    }
    match msg {
        // Only the password page ever has the keyboard.
        WM_CHAR => {
            with_app(|app| app.key_char(w.0 as u32));
            return LRESULT(0);
        }
        // Not handled here: this can arrive inside a call the app itself
        // made (taking or returning the keyboard).
        WM_ACTIVATE if (w.0 & 0xFFFF) == 0 => {
            // SAFETY: posting to our own window.
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_ISLAND_KEYLOST, WPARAM(0), LPARAM(0));
            }
        }
        WM_ISLAND_KEYLOST => {
            with_app(App::key_lost);
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: forwarding the unmodified message.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

/// Overwrite a text that held a password, and empty it.
fn wipe(text: &mut String) {
    let mut bytes = std::mem::take(text).into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

/// The text on the clipboard, or nothing.
/// <https://learn.microsoft.com/windows/win32/dataxchg/using-the-clipboard#pasting-information-from-the-clipboard>
fn clipboard_text() -> String {
    const CF_UNICODETEXT: u32 = 13;
    let mut text = String::new();
    // SAFETY: the clipboard is opened and closed here; the handle it
    // returns stays the clipboard's and is only read while locked.
    unsafe {
        if OpenClipboard(None).is_err() {
            return text;
        }
        if let Ok(handle) = GetClipboardData(CF_UNICODETEXT) {
            let global = windows::Win32::Foundation::HGLOBAL(handle.0);
            let data = GlobalLock(global).cast::<u16>();
            if !data.is_null() {
                let mut len = 0;
                while len < 4096 && *data.add(len) != 0 {
                    len += 1;
                }
                text = String::from_utf16_lossy(std::slice::from_raw_parts(data, len));
                let _ = GlobalUnlock(global);
            }
        }
        let _ = CloseClipboard();
    }
    text
}

fn register_class(hinstance: HINSTANCE, name: &str, proc: WNDPROC) -> Result<()> {
    let class = wide(name);
    // SAFETY: standard window class registration; pointers outlive the call.
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: proc,
            hInstance: hinstance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: pcwstr(&class),
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(Error::from_thread());
        }
    }
    Ok(())
}

pub fn run(opts: Options) -> Result<i32> {
    let clock = Clock::start();
    // `CREST_TRACE=1`: where the start-up time goes, on stderr.
    let trace = std::env::var_os("CREST_TRACE").is_some();
    let t0 = std::time::Instant::now();
    let mark = move |what: &str| {
        if trace {
            eprintln!(
                "trace {:6.1} ms  {:5.1} MB private  {what}",
                t0.elapsed().as_secs_f64() * 1000.0,
                memory_usage().1 as f64 / 1_048_576.0
            );
        }
    };
    mark("run");
    // Whatever goes wrong, give the reserved strip of screen back.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        appbar::remove_all();
        default_hook(info);
    }));

    // SAFETY: plain query for this module's handle.
    let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
    // Something at the top of the screen at once; the bar proper needs the
    // compositor first (see `splash.rs`). Glass cannot be matched by a plain
    // colour, so there it is the veil's tone over a dark background.
    let strip_colour = if island_render::glass::enabled() {
        0x1F1F23
    } else {
        0x0B0B0D
    };
    let displays = monitors();
    mark("displays listed");
    let splash = crate::splash::show(hinstance, &displays, strip_colour, BAR::HEIGHT);
    mark("plain strip shown");
    register_class(hinstance, CONTROL_CLASS, Some(control_proc))?;
    register_class(hinstance, BAR_CLASS, Some(bar_proc))?;
    register_class(hinstance, PANEL_CLASS, Some(panel_proc))?;
    register_class(hinstance, CONTROLS_CLASS, Some(panel_proc))?;
    let created = wide("TaskbarCreated");
    // SAFETY: valid null-terminated string.
    TASKBAR_CREATED.store(
        unsafe { RegisterWindowMessageW(pcwstr(&created)) },
        Ordering::Relaxed,
    );

    let class = wide(CONTROL_CLASS);
    let title = wide(if opts.test_instance {
        TEST_TITLE
    } else {
        TITLE
    });
    // A top-level window that is never shown: it still receives display,
    // settings and Explorer-restart broadcasts.
    // SAFETY: class registered above; pointers outlive the call.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            pcwstr(&class),
            pcwstr(&title),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )?
    };

    let comp = Composition::new()?;
    mark("compositor");
    let gfx = Rc::new(Gfx::new(&comp.compositor, Theme::DARK.font_family)?);
    mark("graphics devices");
    let first_view = View::of(opts.base, opts.base);
    let motion = Rc::new(Motion::new(&comp.compositor, target_view(first_view))?);
    let raw_hwnd = hwnd.0 as isize;
    gfx.on_device_replaced(move || {
        // SAFETY: posting to a window handle is safe from any thread; if the
        // window is gone the post simply fails.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw_hwnd as *mut _)),
                WM_ISLAND_REDRAW,
                WPARAM(0),
                LPARAM(0),
            );
        }
    })?;

    let click_log = match &opts.click_log {
        Some(p) => Some(
            File::create(p)
                .map_err(|e| Error::new(windows::Win32::Foundation::E_FAIL, e.to_string()))?,
        ),
        None => None,
    };
    let mut app = Box::new(App {
        hwnd,
        hinstance,
        comp,
        gfx,
        motion,
        monitors: Vec::new(),
        mirror: MorphMirror::at_rest(target_view(first_view)),
        interaction: Interaction::new(opts.base, opts.trigger),
        tuning: Tuning::default(),
        clock,
        inert: opts.inert,
        tracking: None,
        active: 0,
        last_hit: Hit::Outside,
        raw_input: false,
        hot_button: None,
        pressed_button: None,
        system: None,
        sys: SysState {
            volume: None,
            volume_seen: false,
            battery: None,
            radios: [RadioState::Unavailable; 2],
            brightness: None,
            media: None,
            wifi_name: None,
            networks: None,
            devices: Vec::new(),
            mic: None,
            mixer: Mixer::default(),
            apps: Vec::new(),
            apps_armed: None,
            apps_scroll: 0,
            apps_menu_hot: None,
            awake: false,
            quick: None,
            power_armed: None,
            wifi_scanning: false,
            wifi_limited: false,
            wifi_busy: None,
            bt_busy: None,
            key: None,
            notices: None,
            note: String::new(),
        },
        fixed: opts.fixed,
        test_instance: opts.test_instance,
        button_hot: false,
        button_pressed: false,
        dragging: None,
        knob: None,
        pressed_control: None,
        bar_press: None,
        hot_control: None,
        cal_month: (2000, 1),
        notice_scroll: 0,
        page: Page::Main,
        media_timer: false,
        timer: island_core::Timer::default(),
        watch: island_core::Stopwatch::default(),
        chip_text: (String::new(), String::new()),
        rings_left: 0,
        click_log,
        anim_until: 0.0,
        anim_timer: false,
        shown_mode: opts.base,
        prev_mode: opts.base,
        replay_to: None,
        transitions: 0,
        frames: FrameMonitor::start(),
        lab: None,
        stress: None,
        trigger: opts.trigger,
        quitting: false,
        splash: Some(splash),
    });
    for info in monitors() {
        let bar = MonitorBar::create(&app.parts(), info, first_view)?;
        mark("monitor bar created");
        for note in bar.scene.notes() {
            eprintln!("crest-island: {note}");
        }
        app.monitors.push(bar);
    }
    if app.monitors.is_empty() {
        return Err(Error::new(
            windows::Win32::Foundation::E_FAIL,
            "no monitors found",
        ));
    }
    app.update_clock();
    mark("clock drawn");
    if !app.fixed {
        // Chip A is the timer's chip: a click on it opens the timer page.
        let now = app.now();
        app.signal(InteractionEvent::MainOpensControl(true), now);
    }
    // The bar's first picture reaches the screen a few frames after this;
    // the plain strips stay behind it until then, so the top is never bare.
    // SAFETY: timer on our own window.
    unsafe {
        SetTimer(Some(hwnd), TIMER_SPLASH, SPLASH_HOLD_MS, None);
    }
    // Start the integrations last: their first reports arrive as messages.
    app.system = Some(System::start(std::sync::Arc::new(move || {
        // SAFETY: posting to a window handle is safe from any thread; if the
        // window is gone the post simply fails.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw_hwnd as *mut _)),
                WM_ISLAND_SYSTEM,
                WPARAM(0),
                LPARAM(0),
            );
        }
    })));
    // Ask to be told when the battery's charge changes. Without this the
    // window only hears of a change of power source, and the figure stood
    // still between two of those (it read 93 % at 50 %).
    // <https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-registerpowersettingnotification>
    // <https://learn.microsoft.com/windows/win32/power/power-setting-guids>
    // The registration lasts as long as the window, so the handle is not kept.
    // SAFETY: a live window handle and a GUID that outlives the call.
    let asked = unsafe {
        RegisterPowerSettingNotification(
            HANDLE(raw_hwnd as *mut _),
            &BATTERY_PERCENTAGE_REMAINING,
            windows::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_WINDOW_HANDLE,
        )
    };
    if let Err(e) = asked {
        eprintln!("crest-island: battery notifications: {e}");
    }
    mark("integrations started");
    if opts.lab {
        app.lab = Some(Lab::create(&app)?);
    }
    if let Some(seconds) = opts.stress_seconds {
        app.set_stress(true);
        if let Some(s) = &mut app.stress {
            s.until = Some(clock.now() + seconds);
            s.report = opts.report.clone();
        }
    }
    // The first rest comes once start-up has settled.
    // SAFETY: timer on our own window.
    unsafe {
        SetTimer(Some(app.hwnd), TIMER_REST, REST_AFTER_MS, None);
    }
    APP.with(|cell| *cell.borrow_mut() = Some(app));

    // SAFETY: standard message loop.
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if let Some(Some(lab_hwnd)) = with_app(|a| a.lab.as_ref().map(|l| l.hwnd)) {
                if IsDialogMessageW(lab_hwnd, &msg).as_bool() {
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // Drop the app (and its composition objects) on this thread.
    APP.with(|cell| cell.borrow_mut().take());
    appbar::remove_all();
    Ok(0)
}

/// Open a Windows settings page or system list. Runs on its own thread so
/// the bar never waits for the shell.
/// Sleep (0), restart (1) or shut down (2), on the user's second click.
/// Restart and shut down go through Windows' own `shutdown.exe`:
/// <https://learn.microsoft.com/windows-server/administration/windows-commands/shutdown>
fn power_action(action: usize) {
    if action == 0 {
        // Returns only when the PC wakes: never on the UI thread.
        std::thread::spawn(island_system::sleep_now);
        return;
    }
    if let Some(program) = island_system::system_program("shutdown.exe") {
        let _ = std::process::Command::new(program)
            .args([if action == 1 { "/r" } else { "/s" }, "/t", "0"])
            .spawn();
    }
}

/// Open what Windows itself offers for a quick setting it gives apps no
/// way to switch. The settings pages are the documented `ms-settings:`
/// ones: <https://learn.microsoft.com/windows/apps/develop/launch/launch-settings>
///
/// Three have no documented address, so Windows' own programs are started
/// instead when they are present (not on Microsoft Learn; checked on build
/// 26300), with a documented settings page to fall back on:
/// `DisplaySwitch.exe` shows the Project panel, `LiveCaptions.exe` starts
/// live captions, and `ms-settings-connectabledevices:devicediscovery` is
/// the Cast panel.
fn open_quick(quick: Quick) {
    let program = |name: &str, fallback: &'static str| match island_system::system_program(name) {
        Some(path) => open_target(path.to_string_lossy().into_owned()),
        None => open_uri(fallback),
    };
    match quick {
        Quick::Airplane => open_uri("ms-settings:network-airplanemode"),
        Quick::Hotspot => open_uri("ms-settings:network-mobilehotspot"),
        Quick::Saver => open_uri("ms-settings:batterysaver"),
        Quick::NightLight => open_uri("ms-settings:nightlight"),
        Quick::Nearby => open_uri("ms-settings:crossdevice"),
        Quick::Project => program("DisplaySwitch.exe", "ms-settings:display"),
        Quick::Cast => open_uri("ms-settings-connectabledevices:devicediscovery"),
        Quick::Access => open_uri("ms-settings:easeofaccess-display"),
        Quick::Captions => program(
            "LiveCaptions.exe",
            "ms-settings:easeofaccess-closedcaptioning",
        ),
        Quick::Focus => open_uri("ms-settings:quiethours"),
        Quick::Display => open_uri("ms-settings:display"),
    }
}

fn open_uri(uri: &'static str) {
    open_target(uri.to_string());
}

/// Whether a notification's title is a file name ("photo.jpg").
fn looks_like_file(title: &str) -> bool {
    let name = title.trim();
    match name.rsplit_once('.') {
        Some((stem, ext)) => {
            !stem.is_empty()
                && (1..=5).contains(&ext.len())
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
                && !name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        }
        None => false,
    }
}

/// Go to what a notification is about. Windows has no API for acting on
/// another app's notification, so: when its title names a file that is in the
/// Downloads folder (or one folder down), show that file selected in
/// Explorer; otherwise bring up the app it came from. Off the UI thread.
fn open_notice(title: String, app_id: Option<String>) {
    std::thread::spawn(move || {
        let found = looks_like_file(&title)
            .then(|| std::env::var_os("USERPROFILE"))
            .flatten()
            .and_then(|home| {
                let downloads = PathBuf::from(home).join("Downloads");
                let name = title.trim();
                let direct = downloads.join(name);
                if direct.is_file() {
                    return Some(direct);
                }
                std::fs::read_dir(&downloads)
                    .ok()?
                    .flatten()
                    .take(2000)
                    .map(|e| e.path().join(name))
                    .find(|p| p.is_file())
            });
        match (found, app_id) {
            (Some(path), _) => {
                // Explorer's own switch for "open the folder with this
                // item selected".
                let _ = std::process::Command::new("explorer.exe")
                    .arg(format!("/select,{}", path.display()))
                    .spawn();
            }
            (None, Some(id)) => open_target(format!("shell:AppsFolder\\{id}")),
            (None, None) => {}
        }
    });
}

/// Hand a URI or shell item to the shell, off the UI thread.
fn open_target(target: String) {
    std::thread::spawn(move || {
        let (verb, target) = (wide("open"), wide(&target));
        // SAFETY: both strings are null-terminated and outlive the call.
        unsafe {
            ShellExecuteW(
                None,
                pcwstr(&verb),
                pcwstr(&target),
                None,
                None,
                SW_SHOWNORMAL,
            );
        }
    });
}
