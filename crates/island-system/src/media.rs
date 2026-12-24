//! The system media session (what the hardware media keys control).
//! <https://learn.microsoft.com/uwp/api/windows.media.control.globalsystemmediatransportcontrolssessionmanager>
//!
//! Sessions can appear and vanish quickly: every read tolerates failure and
//! refreshes are coalesced. Titles are held in memory only, never logged.

use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};

use crate::wait::{init_com, wait};
use crate::{Event, Out};

#[derive(Clone, Debug, PartialEq)]
pub struct MediaState {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// Position in seconds at `at`, and total length; `None` when the app
    /// playing does not report a timeline.
    pub timeline: Option<(f64, f64)>,
    /// When `timeline` was true. While playing, position advances from here.
    pub at: Instant,
    pub can_toggle: bool,
    pub can_next: bool,
    pub can_previous: bool,
}

impl MediaState {
    /// Position in seconds at `now`, clamped to the length.
    pub fn position(&self, now: Instant) -> Option<f64> {
        let (pos, len) = self.timeline?;
        let run = if self.playing {
            now.saturating_duration_since(self.at).as_secs_f64()
        } else {
            0.0
        };
        Some((pos + run).clamp(0.0, len.max(0.0)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaAction {
    TogglePlay,
    Next,
    Previous,
}

pub(crate) enum Cmd {
    Do(MediaAction),
    Refresh,
}

const CALL_TIMEOUT: Duration = Duration::from_secs(2);
/// 100 ns ticks between 1601-01-01 (Windows time) and 1970-01-01.
const EPOCH_GAP_TICKS: i64 = 116_444_736_000_000_000;

fn now_ticks() -> i64 {
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (unix.as_nanos() / 100) as i64 + EPOCH_GAP_TICKS
}

fn read(session: &Session) -> Option<MediaState> {
    let props = wait(session.TryGetMediaPropertiesAsync(), CALL_TIMEOUT)?;
    let info = session.GetPlaybackInfo().ok()?;
    let status = info.PlaybackStatus().ok()?;
    if status == Status::Closed {
        return None;
    }
    let playing = status == Status::Playing;
    let controls = info.Controls().ok();
    let flag = |f: fn(&_) -> windows::core::Result<bool>| {
        controls.as_ref().and_then(|c| f(c).ok()).unwrap_or(false)
    };
    let timeline = session.GetTimelineProperties().ok().and_then(|t| {
        let start = t.StartTime().ok()?.duration;
        let end = t.EndTime().ok()?.duration;
        let mut pos = t.Position().ok()?.duration;
        let len = (end - start) as f64 / 1e7;
        if len <= 0.5 {
            return None;
        }
        if playing {
            // "The playback position, current as of LastUpdatedTime."
            let age = now_ticks() - t.LastUpdatedTime().ok()?.universal_time;
            if (0..36_000_000_000).contains(&age) {
                pos += age;
            }
        }
        Some((((pos - start) as f64 / 1e7).clamp(0.0, len), len))
    });
    Some(MediaState {
        title: props
            .Title()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default(),
        artist: props
            .Artist()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default(),
        playing,
        timeline,
        at: Instant::now(),
        can_toggle: flag(|c| c.IsPlayPauseToggleEnabled()),
        can_next: flag(|c| c.IsNextEnabled()),
        can_previous: flag(|c| c.IsPreviousEnabled()),
    })
}

/// A session with our change handlers attached.
struct Watched {
    session: Session,
    tokens: [i64; 3],
}

impl Watched {
    fn new(session: Session, tx: &Sender<Cmd>) -> Self {
        let handler = |tx: &Sender<Cmd>| {
            let tx = tx.clone();
            move || {
                let _ = tx.send(Cmd::Refresh);
            }
        };
        let (a, b, c) = (handler(tx), handler(tx), handler(tx));
        let tokens = [
            session
                .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                    a();
                    Ok(())
                }))
                .unwrap_or(0),
            session
                .PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                    b();
                    Ok(())
                }))
                .unwrap_or(0),
            session
                .TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
                    c();
                    Ok(())
                }))
                .unwrap_or(0),
        ];
        Self { session, tokens }
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.tokens[0]);
        let _ = self.session.RemovePlaybackInfoChanged(self.tokens[1]);
        let _ = self.session.RemoveTimelinePropertiesChanged(self.tokens[2]);
    }
}

pub(crate) fn start(out: Out) -> Sender<Cmd> {
    let (tx, rx) = channel::<Cmd>();
    let own = tx.clone();
    std::thread::spawn(move || {
        init_com();
        let Some(manager) = wait(Manager::RequestAsync(), Duration::from_secs(5)) else {
            out.send(Event::Media(None));
            return;
        };
        let changed = own.clone();
        let _ = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
            let _ = changed.send(Cmd::Refresh);
            Ok(())
        }));
        let mut watched: Option<Watched> = None;
        let mut last: Option<MediaState> = None;
        let mut first = true;
        let mut pending = Some(Cmd::Refresh);
        loop {
            let Some(cmd) = pending.take().or_else(|| rx.recv().ok()) else {
                return;
            };
            match cmd {
                Cmd::Refresh => {
                    // A burst of change events needs one read.
                    while let Ok(next) = rx.try_recv() {
                        if let Cmd::Do(_) = next {
                            pending = Some(next);
                            break;
                        }
                    }
                    // No current session is reported as an error by the bindings.
                    let current = manager.GetCurrentSession().ok();
                    let same = match (&watched, &current) {
                        (Some(w), Some(s)) => w.session == *s,
                        (None, None) => true,
                        _ => false,
                    };
                    if !same {
                        // Detach from the old session before attaching to the new.
                        drop(watched.take());
                        watched = current.map(|s| Watched::new(s, &own));
                    }
                    let state = watched.as_ref().and_then(|w| read(&w.session));
                    // Position ticks along by itself; only report real changes.
                    let unchanged = match (&state, &last) {
                        (Some(a), Some(b)) => {
                            a.title == b.title
                                && a.artist == b.artist
                                && a.playing == b.playing
                                && (a.can_toggle, a.can_next, a.can_previous)
                                    == (b.can_toggle, b.can_next, b.can_previous)
                                && match (a.timeline, b.position(a.at), b.timeline) {
                                    (Some((p, l)), Some(expected), Some((_, bl))) => {
                                        (p - expected).abs() < 1.5 && (l - bl).abs() < 0.5
                                    }
                                    (None, _, None) => true,
                                    _ => false,
                                }
                        }
                        (None, None) => true,
                        _ => false,
                    };
                    if !unchanged || first {
                        first = false;
                        last = state.clone();
                        out.send(Event::Media(state));
                    }
                }
                Cmd::Do(action) => {
                    let ok = watched.as_ref().is_some_and(|w| {
                        let op = match action {
                            MediaAction::TogglePlay => w.session.TryTogglePlayPauseAsync(),
                            MediaAction::Next => w.session.TrySkipNextAsync(),
                            MediaAction::Previous => w.session.TrySkipPreviousAsync(),
                        };
                        wait(op, CALL_TIMEOUT) == Some(true)
                    });
                    if !ok {
                        out.send(Event::MediaFailed("The app did not respond"));
                        // Put the controls back to the real state.
                        last = None;
                        pending = Some(Cmd::Refresh);
                    }
                }
            }
        }
    });
    tx
}
