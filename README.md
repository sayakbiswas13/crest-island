<p align="center">
  <img src="docs/banner.png" alt="Crest Island: a top bar for Windows 11">
</p>

<h1 align="center">Crest Island</h1>

<p align="center">
  <a href="https://github.com/sayakbiswas13/crest-island/releases/latest"><img src="https://img.shields.io/github/v/release/sayakbiswas13/crest-island?color=63e6be&label=release" alt="Latest release"></a>
  <a href="https://github.com/sayakbiswas13/crest-island/releases"><img src="https://img.shields.io/github/downloads/sayakbiswas13/crest-island/total?color=63e6be" alt="Downloads"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-63e6be" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/Windows-11-2b6cb0" alt="Windows 11">
  <img src="https://img.shields.io/badge/built%20with-Rust-b7410e" alt="Built with Rust">
</p>

<p align="center">
  <a href="https://github.com/sayakbiswas13/crest-island/releases/latest"><b>Download</b></a> ·
  <a href="#what-it-does">Features</a> ·
  <a href="#build-from-source">Build</a> ·
  <a href="CONTRIBUTING.md">Contribute</a> ·
  <a href="https://github.com/sayakbiswas13/crest-island/issues">Report a problem</a>
</p>

A top bar for Windows 11, written in Rust. It docks across the top edge of every
monitor, reserves its strip of screen like the taskbar does, and puts status
icons, a control center, notifications, a calendar and a list of background apps
one click away.

It is a normal desktop program: no injection into Explorer or any other process,
no admin rights, no telemetry, no web view.

<p align="center">
  <img src="docs/demo.gif" width="448" alt="Switching between the calendar, battery and sound drop-downs">
</p>

<table>
  <tr>
    <td><img src="docs/card-control.png" alt="Control center"></td>
    <td><img src="docs/card-calendar.png" alt="Calendar"></td>
    <td><img src="docs/card-battery.png" alt="Battery and power"></td>
  </tr>
</table>

<sub>Real captures of the running app. The network name and media title in the control center are covered.</sub>

## Download and install

1. Download `CrestIsland-<version>-win-x64.zip` from the
   [latest release](https://github.com/sayakbiswas13/crest-island/releases/latest).
2. Extract it anywhere and double-click **Install.cmd**.

That is all: no admin rights, nothing to build. The bar appears at the top of
every monitor and starts with Windows from then on. The extracted folder can be
deleted afterwards.

- **To remove it**, run `Uninstall.cmd` in `%LOCALAPPDATA%\Programs\CrestIsland`
  (or the one in the extracted folder).
- **To update**, download the newer zip and run its `Install.cmd`.
- The program is not code-signed yet, so Windows SmartScreen or your browser may
  warn about an unknown publisher when you download or run it.
- For notifications to update the moment they arrive, switch on **Developer
  Mode** (Settings > System > For developers) before installing. Without it
  everything still works; the notification list then refreshes when the
  pointer comes onto the bar or the page opens.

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
  - **Bluetooth**: paired devices; connect or disconnect headphones, earbuds
    and speakers with one click.
  - **Wi-Fi**: networks in range; join a saved one with a click, or a new one
    by typing its password in the drop-down; disconnect.
  - **Sound**: output and microphone level, mute, a volume per app, and
    switching the default output or microphone.
  - **Battery**: charge, time left, power mode (efficiency / balanced /
    performance), energy saver, battery usage, and Sleep / Restart / Shut down
    (each asks for a second click). The bar's battery icon gains a bolt while
    plugged in.
  - **Notifications**: the six newest with app icons, dismiss, clear all;
    a click opens the app (or the file, for a download).
  - **Date and time**: a month calendar.
- **Control center**: pills for Wi-Fi, Bluetooth, mobile hotspot, microphone,
  keep awake and energy saver; media controls for the current media session;
  round tiles for airplane mode, night light, focus, nearby sharing, project,
  cast, accessibility, live captions, display, screen snip, lock and Settings
  (hover one to see its name); brightness and volume sliders. Hotspot,
  microphone and keep awake switch in place. Windows gives apps no way to
  switch the others, so those tiles open Windows' own page or panel for them.
- **Motion**: drop-downs grow out of the item that opened them, slide across
  when you pick another item, and highlights glide. Animation runs in the
  system compositor.
- **Starts at sign-in** and is restarted by a small supervisor if it crashes
  (with a cap on repeated restarts).

## Requirements

- Windows 11 (developed on build 26300; older Windows 11 builds are untested).
- To build it yourself: Rust (stable, `x86_64-pc-windows-msvc`), Visual Studio
  Build Tools with the C++ x64 tools, and a Windows 11 SDK.

## Build from source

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

## Install your own build

```powershell
powershell -ExecutionPolicy Bypass -File .\packaging\install.ps1
```

This is what `Install.cmd` in a release runs. It copies the release build to `%LOCALAPPDATA%\Programs\CrestIsland`,
registers its package identity for your user (a loose, unsigned registration,
which Windows only allows with Developer Mode on; skipped with a note
otherwise), makes it start at sign-in
(a scheduled task named "Crest Island", which Windows starts sooner than its
Run list; an entry under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
if the task cannot be made), and starts it.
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
use. A few things do not, and may stop working after a Windows update:

- **Switching the default sound device** uses the undocumented `IPolicyConfig`
  COM interface (Windows has no documented way to do this). A refusal is shown
  on the page.
- **The background apps list** reads `HKCU\Control Panel\NotifyIconSettings`
  (Windows' own record of programs that have shown a tray icon) to decide which
  running programs to list. It is only read. If it is missing, the list falls
  back to programs that own a window but show none.

- **Power mode** on the battery page uses two functions `powrprof.dll` exports
  without documentation (`PowerGetEffectiveOverlayScheme`,
  `PowerSetActiveOverlayScheme`). They are looked up by name; if either is
  missing the row is left out.
- **Project, Cast and Live captions** have no documented address, so the tiles
  start Windows' own `DisplaySwitch.exe`, `LiveCaptions.exe` and the
  `ms-settings-connectabledevices:devicediscovery` panel, falling back to a
  documented Settings page when a program is not there.

## Known limits

- The background apps menu offers Crest Island's own actions. It cannot show a
  program's own tray menu: Windows has no API for reading other programs' tray
  icons.
- Only Bluetooth audio devices (headphones, earbuds, speakers) can be
  connected or disconnected from the list; phones, watches, mice and keyboards
  are listed only.
- No Dark Mode, Focus or sharing tiles (no documented API).
- A Wi-Fi network with a sign-in of its own (work or school networks) opens
  Windows' own network list. The password field takes typing, Backspace and
  paste at its end; there is no cursor movement inside it.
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
