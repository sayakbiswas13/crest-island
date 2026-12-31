//! Crest Island: entry point and command line.
//!
//! ```text
//! crest-island                  run the top bar
//! crest-island --lab            run with the debug motion lab
//! crest-island --stress 600 --report out.txt
//!                               self-driven random transitions, then exit
//! crest-island --selftest dock|motion|clickthrough|launch --out DIR
//!                               automated checks (some move the mouse)
//! ```
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod appbar;
mod autostart;
mod bar;
mod capture;
mod frames;
mod lab;
mod probe;
mod selftest;
mod splash;
mod supervisor;
mod util;

use std::path::PathBuf;

use island_core::{ExpandTrigger, Mode};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

use bar::Options;

fn main() {
    // SAFETY: called once, before any window exists.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Glass unless Windows' transparency effects are off, or `--solid`.
    island_render::glass::set_enabled(!flag(&args, "--solid") && util::transparency_on());
    let code = match run(&args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("crest-island: {e}");
            1
        }
    };
    std::process::exit(code);
}

fn value<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn run(args: &[String]) -> Result<i32, String> {
    if let Some(rect) = value(args, "--probe") {
        let log = value(args, "--log").ok_or("--probe needs --log")?;
        return probe::run(rect, log.as_ref()).map_err(|e| e.to_string());
    }
    if let Some(mode) = value(args, "--autostart") {
        match mode {
            "on" => autostart::set(true)?,
            "off" => autostart::set(false)?,
            _ => {}
        }
        match autostart::current() {
            Some(command) => println!("starts at sign-in: {command}"),
            None => println!("does not start at sign-in"),
        }
        return Ok(0);
    }
    if flag(args, "--sound-switch-check") {
        // Sets the default output to what it already is: changes nothing.
        match island_system::sound_switch_check() {
            Some(true) => println!("switch call accepted"),
            Some(false) => println!("switch call REFUSED"),
            None => println!("no output device"),
        }
        return Ok(0);
    }
    if flag(args, "--power-mode-check") {
        // Sets the power mode to what it already is: changes nothing.
        match island_system::power_mode_check() {
            Ok(mode) => println!("power mode {mode}: set call accepted"),
            Err(why) => println!("power mode: {why}"),
        }
        return Ok(0);
    }
    // Read-only: the Bluetooth audio drivers found, and the paired devices
    // with whether each is seen as an audio device. Asks nothing of them.
    if flag(args, "--bt-probe") {
        for line in island_system::probe_audio() {
            println!("driver  {line}");
        }
        let system = island_system::System::start(std::sync::Arc::new(|| {}));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(4);
        let mut last = Vec::new();
        while std::time::Instant::now() < until {
            while let Some(event) = system.poll() {
                if let island_system::Event::Devices(list) = event {
                    last = list;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        for d in last {
            println!(
                "paired  {} connected={} audio={} [{}]",
                d.name, d.connected, d.audio, d.container
            );
        }
        return Ok(0);
    }
    // What the Wi-Fi service answers. `--wifi-probe cycle` also leaves the
    // connected network and joins it again (offline for a few seconds);
    // `--wifi-probe profiles` saves and removes a made-up profile of each kind.
    if let Some(mode) = value(args, "--wifi-probe") {
        for line in island_system::probe_wifi(mode == "cycle", mode == "profiles") {
            println!("{line}");
        }
        return Ok(0);
    }
    if flag(args, "--system-exercise") {
        return Ok(system_exercise());
    }
    if let Some(seconds) = value(args, "--system-probe") {
        return Ok(system_probe(
            seconds.parse().unwrap_or(3.0),
            flag(args, "--wifi-scan"),
        ));
    }
    if let Some(name) = value(args, "--selftest") {
        let out = PathBuf::from(value(args, "--out").unwrap_or("out"));
        std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        return selftest::run(name, &out, args);
    }

    let base = match value(args, "--base") {
        // Without media nothing is shown until something plays.
        None | Some("idle") => Mode::Idle,
        Some("compact") => Mode::Compact,
        Some("split") => Mode::Split,
        Some(other) => return Err(format!("unknown --base {other}")),
    };
    let trigger = match value(args, "--trigger") {
        None | Some("click") => ExpandTrigger::Click,
        Some("hover") => ExpandTrigger::Hover,
        Some(other) => return Err(format!("unknown --trigger {other}")),
    };
    let test_instance = flag(args, "--test-instance");

    // The supervised bar itself. Test instances, the motion lab and the
    // stress run are started directly, so the self-tests see their own exits.
    let child = flag(args, supervisor::CHILD_FLAG);
    let supervise = !child
        && !test_instance
        && !flag(args, "--lab")
        && value(args, "--stress").is_none()
        && !flag(args, "--no-supervisor");

    // Single instance. Test instances use their own name so the self-tests
    // can run while the real bar is up; the supervisor holds the real name
    // and its child a second one.
    let name = util::wide(if test_instance {
        "Local\\CrestIsland.Test"
    } else if child {
        "Local\\CrestIsland.Bar"
    } else {
        "Local\\CrestIsland.Instance"
    });
    // SAFETY: valid null-terminated name; the handle lives until exit.
    let _mutex =
        unsafe { CreateMutexW(None, true, util::pcwstr(&name)) }.map_err(|e| e.to_string())?;
    // SAFETY: reads the calling thread's last error set by CreateMutexW.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        eprintln!("crest-island: already running");
        return Ok(0);
    }
    if supervise {
        return supervisor::run(args);
    }

    let opts = Options {
        base,
        trigger,
        inert: flag(args, "--inert"),
        click_log: value(args, "--click-log").map(PathBuf::from),
        test_instance,
        lab: flag(args, "--lab"),
        fixed: value(args, "--base").is_some()
            || flag(args, "--lab")
            || flag(args, "--inert")
            || value(args, "--stress").is_some(),
        stress_seconds: value(args, "--stress").and_then(|s| s.parse().ok()),
        report: value(args, "--report").map(PathBuf::from),
    };
    bar::run(opts).map_err(|e| e.to_string())
}

/// Print what the Windows integrations report for a few seconds. Read-only:
/// nothing is changed. Media titles are never printed, only their lengths.
fn system_probe(seconds: f64, scan_wifi: bool) -> i32 {
    use island_system::{Event, System};
    let system = System::start(std::sync::Arc::new(|| {}));
    system.refresh_mixer();
    system.refresh_apps();
    // Listing networks may make Windows ask for location access.
    if scan_wifi {
        system.scan_wifi();
    }
    let start = std::time::Instant::now();
    while start.elapsed().as_secs_f64() < seconds {
        while let Some(event) = system.poll() {
            let at = start.elapsed().as_secs_f64() * 1000.0;
            match event {
                Event::Media(Some(m)) => println!(
                    "{at:7.0} ms  Media: title {} chars, artist {} chars, playing {}, timeline {:?}, toggle/next/prev/seek {}/{}/{}/{}, cover {}",
                    m.title.chars().count(),
                    m.artist.chars().count(),
                    m.playing,
                    m.timeline.map(|(p, l)| (p.round(), l.round())),
                    m.can_toggle,
                    m.can_next,
                    m.can_previous,
                    m.can_seek,
                    m.art.as_ref().map_or("none".to_string(), |a| format!("{0} x {0}", a.side))
                ),
                // Names stay out of the output; counts are enough to check.
                Event::WifiName(n) => println!(
                    "{at:7.0} ms  WifiName: {}",
                    n.map_or("none".to_string(), |n| format!("{} chars", n.chars().count()))
                ),
                Event::Mic(m) => println!("{at:7.0} ms  Mic: {m:?}"),
                Event::Apps(apps) => println!(
                    "{at:7.0} ms  Apps: {} in the background, {} with an icon",
                    apps.len(),
                    apps.iter().filter(|a| a.icon.is_some()).count()
                ),
                Event::AppsFailed(why) => println!("{at:7.0} ms  AppsFailed: {why}"),
                Event::Quick(q) => println!(
                    "{at:7.0} ms  Quick: hotspot {:?}, power mode {:?}, energy saver {}",
                    q.hotspot,
                    q.power_mode,
                    if q.energy_saver { "on" } else { "off" }
                ),
                Event::WifiScanning(on) => println!("{at:7.0} ms  WifiScanning: {on}"),
                Event::WifiLimited(on) => println!("{at:7.0} ms  WifiLimited: {on}"),
                Event::QuickFailed(why) => println!("{at:7.0} ms  QuickFailed: {why}"),
                Event::SoundFailed(why) => println!("{at:7.0} ms  SoundFailed: {why}"),
                // Counts only: device and app names are the user's.
                Event::Mixer(m) => println!(
                    "{at:7.0} ms  Mixer: {} outputs, {} inputs, mic level {:?}, {} apps",
                    m.outputs.len(),
                    m.inputs.len(),
                    m.mic_level,
                    m.apps.len()
                ),
                Event::Notices(n) => println!(
                    "{at:7.0} ms  Notices ({}): {}",
                    if island_system::official_change_event() {
                        "official event"
                    } else {
                        "fallback"
                    },
                    match n {
                    island_system::Notices::List(l) => format!(
                            "{} listed, {} with an app icon",
                            l.len(),
                            l.iter().filter(|n| n.icon.is_some()).count()
                        ),
                    island_system::Notices::NoAccess => "no access".to_string(),
                    island_system::Notices::Unavailable => "unavailable".to_string(),
                }),
                Event::Devices(d) => println!(
                    "{at:7.0} ms  Devices: {} paired, {} connected",
                    d.len(),
                    d.iter().filter(|d| d.connected).count()
                ),
                Event::Networks(n) => println!("{at:7.0} ms  Networks: {}", match n {
                    island_system::Networks::List(l) => format!("{} in range", l.len()),
                    other => format!("{other:?}"),
                }),
                other => println!("{at:7.0} ms  {other:?}"),
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    0
}

/// Change volume, mute and play / pause through the integrations, check
/// that Windows reports each change, and put everything back. Touches
/// nothing else (no radios, no brightness). Mute stays on throughout if it
/// was on, so nothing becomes audible.
fn system_exercise() -> i32 {
    use island_system::{Event, MediaAction, System};
    use std::time::{Duration, Instant};
    let system = System::start(std::sync::Arc::new(|| {}));
    system.refresh_mixer();
    let mut volume = None;
    let mut playing: Option<bool> = None;
    let mut can_toggle = false;
    // Take in reports for a while; true once `done` says so.
    let pump =
        |ms: u64,
         volume: &mut Option<island_system::VolumeState>,
         playing: &mut Option<bool>,
         can_toggle: &mut bool,
         done: &dyn Fn(&Option<island_system::VolumeState>, &Option<bool>) -> bool| {
            let end = Instant::now() + Duration::from_millis(ms);
            let start = Instant::now();
            loop {
                while let Some(event) = system.poll() {
                    match event {
                        Event::Volume(v) => *volume = v,
                        Event::Media(m) => {
                            *can_toggle = m.as_ref().is_some_and(|m| m.can_toggle);
                            *playing = m.map(|m| m.playing);
                        }
                        Event::MediaFailed(why) => println!("  media refused: {why}"),
                        _ => {}
                    }
                }
                if done(volume, playing) {
                    return Some(start.elapsed().as_millis());
                }
                if Instant::now() >= end {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
    pump(1500, &mut volume, &mut playing, &mut can_toggle, &|_, _| {
        false
    });
    let Some(first) = volume else {
        println!("no audio output device: nothing to exercise");
        return 1;
    };
    println!(
        "start: volume {:.2}, muted {}, media playing {:?}",
        first.level, first.muted, playing
    );
    let ok = std::cell::Cell::new(true);
    let step = |name: &str, took: Option<u128>| match took {
        Some(ms) => println!("  [ok] {name}: Windows reported it after {ms} ms"),
        None => {
            println!("  [FAIL] {name}: no matching report within 2 s");
            ok.set(false);
        }
    };
    let other = if first.level > 0.5 { 0.30 } else { 0.60 };
    // Mute first if needed, so the level change cannot be heard.
    if !first.muted {
        system.set_muted(true);
        let t = pump(2000, &mut volume, &mut playing, &mut can_toggle, &|v, _| {
            v.is_some_and(|v| v.muted)
        });
        step("mute", t);
    }
    system.set_volume(other);
    let t = pump(2000, &mut volume, &mut playing, &mut can_toggle, &|v, _| {
        v.is_some_and(|v| (v.level - other).abs() < 0.011)
    });
    step(&format!("set volume to {other:.2}"), t);
    if playing.is_some() && can_toggle {
        let before = playing;
        for name in ["play / pause", "play / pause again (restore)"] {
            let from = playing;
            system.media(MediaAction::TogglePlay);
            let t = pump(3000, &mut volume, &mut playing, &mut can_toggle, &|_, p| {
                *p != from
            });
            step(name, t);
        }
        if playing != before {
            println!("  [FAIL] media ended as playing {playing:?}, started as {before:?}");
            ok.set(false);
        }
    } else {
        println!("  [skipped] play / pause: no media session that accepts it right now");
    }
    system.set_volume(first.level);
    let t = pump(2000, &mut volume, &mut playing, &mut can_toggle, &|v, _| {
        v.is_some_and(|v| (v.level - first.level).abs() < 0.001)
    });
    step("restore volume", t);
    if first.muted {
        // Also prove unmute -> mute round trip at the original level only if
        // it was audible before; here it was muted, so leave it muted.
        println!("  [skipped] unmute: it was muted at the start and stays muted");
    } else {
        system.set_muted(false);
        let t = pump(2000, &mut volume, &mut playing, &mut can_toggle, &|v, _| {
            v.is_some_and(|v| !v.muted)
        });
        step("unmute (restore)", t);
    }
    pump(300, &mut volume, &mut playing, &mut can_toggle, &|_, _| {
        false
    });
    let last = volume.unwrap_or(first);
    println!(
        "end:   volume {:.2}, muted {}, media playing {:?}",
        last.level, last.muted, playing
    );
    let same = (last.level - first.level).abs() < 0.001 && last.muted == first.muted;
    println!("RESULT: {}", if ok.get() && same { "PASS" } else { "FAIL" });
    i32::from(!(ok.get() && same))
}
