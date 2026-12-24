# Crest Island

A top bar for Windows 11, written in Rust. It docks across the top edge of every
monitor, reserves its strip of screen like the taskbar does, and puts status
icons, a control center, notifications, a calendar and a list of background apps
one click away.

It is a normal desktop program: no injection into Explorer or any other process,
no admin rights, no telemetry, no web view.

> **Status: early, pre-release.** It is built and used daily on one PC
> (Windows 11 build 26300, two monitors). Expect rough edges. See
> [Known limits](#known-limits).

## What it does

- **Bar on every monitor.** A 32 px strip registered as a Windows app bar, so
  maximised windows start below it. The space is given back on exit, and
  Windows gives it back by itself if the process is killed.
- **Status icons**, each opening its own drop-down:
  - **Background apps**: programs that have a tray icon, with Open, Quit,
    End task and Show in folder (right click a row, or its "more" button).
  - **Bluetooth**: paired devices (read only).
  - **Wi-Fi**: networks in range; join one that has a saved profile; disconnect.
  - **Sound**: output and microphone level, mute, a volume per app, and
    switching the default output or microphone.
  - **Battery**.
  - **Notifications**: the six newest with app icons, dismiss, clear all;
    a click opens the app (or the file, for a download).
  - **Date and time**: a month calendar.
- **Control center**: Wi-Fi, Bluetooth, microphone mute, keep awake, media
  controls for the current media session, screen snip, Settings, lock,
  brightness and volume sliders.
- **Motion**: drop-downs grow out of the item that opened them, slide across
  when you pick another item, and highlights glide. Animation runs in the
  system compositor.
- **Starts at sign-in** and is restarted by a small supervisor if it crashes
  (with a cap on repeated restarts).

## Requirements

- Windows 11 (developed on build 26300; older Windows 11 builds are untested).
- To build: Rust (stable, `x86_64-pc-windows-msvc`), Visual Studio Build Tools
  with the C++ x64 tools, and a Windows 11 SDK.
- To install with the scripts below: **Developer Mode** switched on in Windows
  Settings (the app is registered as a loose, unsigned package so that Windows
  will deliver notification change events to it).

There is no signed installer yet.

## Build

```powershell
cargo build --release -p island-app
```

The program is `target\release\crest-island.exe`.

## Try it without installing

```powershell
.\target\release\crest-island.exe
```

Quit it from Task Manager (two `crest-island.exe` processes: the supervisor and
the bar; end the supervisor first), or run it with `--no-supervisor` and end the
single process.

Run this way it has no package identity, so the notification list refreshes
only when the pointer comes onto the bar or the page opens.

## Install

```powershell
powershell -ExecutionPolicy Bypass -File .\packaging\install.ps1
```

This copies the release build to `%LOCALAPPDATA%\Programs\CrestIsland`,
registers its package identity for your user, adds a start-at-sign-in entry
under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, and starts it.
Nothing needs admin rights.

Remove all of it:

```powershell
powershell -ExecutionPolicy Bypass -File .\packaging\install.ps1 -Remove
```

## Permissions it asks Windows for

- **Notifications**: reading them goes through Windows' notification listener,
  which you allow or refuse in Settings > Privacy & security > Notifications.
- **Location**: since Windows 11 24H2, listing nearby Wi-Fi networks requires
  location access for the app. Without it the Wi-Fi page says so and links to
  the setting; everything else works.

Notification text, media titles, network and device names are held in memory
only. Nothing is written to disk, logged or sent anywhere.

## Things that are not official Windows APIs

Almost everything uses documented APIs, cited in comments next to their first
use. Two things do not, and may stop working after a Windows update:

- **Switching the default sound device** uses the undocumented `IPolicyConfig`
  COM interface (Windows has no documented way to do this). A refusal is shown
  on the page.
- **The background apps list** reads `HKCU\Control Panel\NotifyIconSettings`
  (Windows' own record of programs that have shown a tray icon) to decide which
  running programs to list. It is only read. If it is missing, the list falls
  back to programs that own a window but show none.

## Known limits

- The background apps menu offers Crest Island's own actions. It cannot show a
  program's own tray menu: Windows has no API for reading other programs' tray
  icons.
- Bluetooth devices cannot be connected or disconnected from the list (no
  documented API).
- No Dark Mode, Focus or sharing tiles (no documented API).
- A Wi-Fi network that needs a password opens Windows' own network list.
- Not built yet: settings, tray icon for the bar itself, album art, timers,
  hiding for fullscreen apps on every code path, a signed installer.
- Measured on the development PC (release build): about 340 ms from launch to
  visible, about 65 MB working set (24 MB private), idle CPU below 0.1 % of one
  core. These are measurements on one machine, not guarantees.

## Layout of the code

| Crate | What it is |
|---|---|
| `crates/island-core` | State machine, layout, spring maths, calendar. Pure Rust, no Windows dependency, unit tested. |
| `crates/island-system` | Windows integrations (audio, mixer, power, radios, Wi-Fi, Bluetooth devices, brightness, media session, notifications, background apps). One background thread each, reporting through a channel. |
| `crates/island-render` | Composition tree, Direct2D / DirectWrite drawing, icons, motion. |
| `crates/island-app` | The program: windows, input, app bar, supervisor, autostart, self-tests. |

Drawing uses the software Direct3D device (WARP) by default, because the bar
only redraws small surfaces when something changes and the compositor does the
animation on the GPU either way; set `CREST_GFX=hardware` to draw with the GPU.

## Checks

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Self-tests that run a second, separate test bar (they animate on screen):

```powershell
.\target\release\crest-island.exe --selftest dock   --out out
.\target\release\crest-island.exe --selftest motion --out out
.\target\release\crest-island.exe --selftest launch --out out
```

`--system-probe 4` prints what the integrations read for four seconds (counts
only, never names or text).

## Contributing

Issues and pull requests are welcome. Please read
[CONTRIBUTING.md](CONTRIBUTING.md) first. Changes reach `main` only through
pull requests merged by the maintainer.

## License

[MIT](LICENSE).

Crest Island is an independent project. It is not affiliated with Microsoft or
Apple, and its icons and artwork are its own.
