//! The system media session (what the hardware media keys control).
//! <https://learn.microsoft.com/uwp/api/windows.media.control.globalsystemmediatransportcontrolssessionmanager>
//!
//! Sessions can appear and vanish quickly: every read tolerates failure and
//! refreshes are coalesced. Titles are held in memory only, never logged.

use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};

use windows::core::Interface;
use windows::Storage::Streams::DataReader;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeMedianCut,
    WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows_future::IAsyncOperation;

use crate::wait::{init_com, wait};
use crate::{Event, Out};

/// The cover picture of what is playing, cut square and scaled down:
/// top-down BGRA with premultiplied alpha, `side * side * 4` bytes. Held in
/// memory only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Art {
    pub side: u32,
    pub bgra: Arc<Vec<u8>>,
}

/// Largest picture kept, in pixels a side: the tile shows it at 36 DIPs, so
/// this is sharp up to 300 % scaling.
const ART_SIDE: u32 = 112;
/// An encoded cover larger than this is not read.
const ART_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Side of the square kept from a `w` x `h` picture, and the size the whole
/// picture is scaled to first so that its shorter side is that square.
/// Small pictures are not enlarged. `None` for an empty picture.
pub fn art_fit(w: u32, h: u32) -> Option<(u32, u32, u32)> {
    let short = w.min(h);
    if short == 0 {
        return None;
    }
    let side = short.min(ART_SIDE);
    let scale = f64::from(side) / f64::from(short);
    let fit = |v: u32| ((f64::from(v) * scale).round() as u32).max(side);
    Some((side, fit(w), fit(h)))
}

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
    /// The app playing accepts a new position.
    pub can_seek: bool,
    pub art: Option<Art>,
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MediaAction {
    TogglePlay,
    Next,
    Previous,
    /// Move to this many seconds from the start.
    Seek(f64),
}

pub(crate) enum Cmd {
    Do(MediaAction),
    Refresh,
}

const CALL_TIMEOUT: Duration = Duration::from_secs(2);
/// After the app took a new position, how long its timeline may still tell
/// the old one. Seen with Windows' own media player class: the timeline was
/// still the old one 1.5 s after the position had changed.
const SEEK_SETTLE: Duration = Duration::from_secs(6);

/// The timeline to show after a seek to `to` seconds made `since` ago: what
/// the app reports once that is near where the seek should have got to,
/// and until then the place asked for (moving on while playing).
pub fn settled(read: (f64, f64), to: f64, since: Duration, playing: bool) -> (f64, f64) {
    let (at, length) = read;
    let run = if playing { since.as_secs_f64() } else { 0.0 };
    let expected = (to + run).min(length);
    if since < SEEK_SETTLE && (at - expected).abs() > 3.0 {
        (expected, length)
    } else {
        read
    }
}
/// 100 ns ticks between 1601-01-01 (Windows time) and 1970-01-01.
const EPOCH_GAP_TICKS: i64 = 116_444_736_000_000_000;

fn now_ticks() -> i64 {
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (unix.as_nanos() / 100) as i64 + EPOCH_GAP_TICKS
}

/// The cover picture of the session's media, if the app gives one.
/// "A reference to a RandomAccessStream of the thumbnail image associated
/// with this content."
/// <https://learn.microsoft.com/uwp/api/windows.media.control.globalsystemmediatransportcontrolssessionmediaproperties.thumbnail>
/// The bytes are read with a deadline and decoded here, off the UI thread.
fn read_art(props: &Properties) -> Option<Art> {
    let stream = wait(props.Thumbnail().ok()?.OpenReadAsync(), CALL_TIMEOUT)?;
    let size = stream.Size().ok()?;
    if size == 0 || size > ART_MAX_BYTES {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    let load = reader
        .LoadAsync(size as u32)
        .and_then(|op| op.cast::<IAsyncOperation<u32>>());
    let loaded = wait(load, CALL_TIMEOUT)?;
    let mut bytes = vec![0u8; loaded as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    let _ = reader.Close();
    decode_art(&bytes)
}

/// Decode an encoded picture and cut the middle square out of it.
/// <https://learn.microsoft.com/windows/win32/api/wincodec/nf-wincodec-iwicimagingfactory-createdecoderfromstream>
fn decode_art(bytes: &[u8]) -> Option<Art> {
    // SAFETY: plain COM calls on a thread that joined an apartment; `bytes`
    // outlives the stream, which is released when this function returns.
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = wic
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h).ok()?;
        let (side, fw, fh) = art_fit(w, h)?;
        let scaler = wic.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&frame, fw, fh, WICBitmapInterpolationModeFant)
            .ok()?;
        let converted = wic.CreateFormatConverter().ok()?;
        converted
            .Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )
            .ok()?;
        let rect = WICRect {
            X: ((fw - side) / 2) as i32,
            Y: ((fh - side) / 2) as i32,
            Width: side as i32,
            Height: side as i32,
        };
        let mut bgra = vec![0u8; (side * side * 4) as usize];
        converted.CopyPixels(&rect, side * 4, &mut bgra).ok()?;
        Some(Art {
            side,
            bgra: Arc::new(bgra),
        })
    }
}

/// What the cover was last read for, so that it is read once per track and
/// again only while the app has not supplied one yet.
#[derive(Default)]
struct ArtCache {
    key: (String, String, String),
    art: Option<Art>,
}

fn read(session: &Session, cache: &mut ArtCache) -> Option<MediaState> {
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
    let text = |s: windows::core::Result<windows::core::HSTRING>| {
        s.map(|s| s.to_string_lossy()).unwrap_or_default()
    };
    let (title, artist) = (text(props.Title()), text(props.Artist()));
    let key = (title.clone(), artist.clone(), text(props.AlbumTitle()));
    if cache.key != key || cache.art.is_none() {
        cache.art = read_art(&props);
        cache.key = key;
    }
    Some(MediaState {
        title,
        artist,
        playing,
        timeline,
        at: Instant::now(),
        can_toggle: flag(|c| c.IsPlayPauseToggleEnabled()),
        can_next: flag(|c| c.IsNextEnabled()),
        can_previous: flag(|c| c.IsPreviousEnabled()),
        can_seek: flag(|c| c.IsPlaybackPositionEnabled()),
        art: cache.art.clone(),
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
        let mut cache = ArtCache::default();
        // The last position the app took, and when.
        let mut sought: Option<(Instant, f64)> = None;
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
                    let mut state = watched.as_ref().and_then(|w| read(&w.session, &mut cache));
                    sought = sought.filter(|(when, _)| when.elapsed() < SEEK_SETTLE);
                    if let (Some((when, to)), Some(s)) = (sought, state.as_mut()) {
                        s.timeline = s
                            .timeline
                            .map(|t| settled(t, to, when.elapsed(), s.playing));
                    }
                    // Position ticks along by itself; only report real changes.
                    let unchanged = match (&state, &last) {
                        (Some(a), Some(b)) => {
                            a.title == b.title
                                && a.artist == b.artist
                                && a.playing == b.playing
                                && (a.can_toggle, a.can_next, a.can_previous, a.can_seek)
                                    == (b.can_toggle, b.can_next, b.can_previous, b.can_seek)
                                && a.art == b.art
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
                            // "The requested playback position to seek to,
                            // specified in ticks."
                            // <https://learn.microsoft.com/uwp/api/windows.media.control.globalsystemmediatransportcontrolssession.trychangeplaybackpositionasync>
                            // The timeline's own values are on the same
                            // scale, so the request is counted from its
                            // start time.
                            MediaAction::Seek(seconds) => w
                                .session
                                .GetTimelineProperties()
                                .and_then(|t| t.StartTime())
                                .and_then(|start| {
                                    w.session.TryChangePlaybackPositionAsync(
                                        start.duration + (seconds.max(0.0) * 1e7) as i64,
                                    )
                                }),
                        };
                        wait(op, CALL_TIMEOUT) == Some(true)
                    });
                    if let (true, MediaAction::Seek(to)) = (ok, action) {
                        // The app's timeline follows a moment later: until
                        // then the place asked for stands, and what the app
                        // says is taken once it agrees or the wait is over.
                        sought = Some((Instant::now(), to));
                        last = None;
                        pending = Some(Cmd::Refresh);
                    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_cover_is_scaled_by_its_shorter_side() {
        assert_eq!(art_fit(1280, 720), Some((ART_SIDE, 199, ART_SIDE)));
        assert_eq!(art_fit(600, 600), Some((ART_SIDE, ART_SIDE, ART_SIDE)));
    }

    #[test]
    fn a_small_cover_is_not_enlarged_and_an_empty_one_is_refused() {
        assert_eq!(art_fit(48, 64), Some((48, 48, 64)));
        assert_eq!(art_fit(0, 64), None);
    }

    #[test]
    fn a_stale_timeline_does_not_undo_a_seek() {
        let s = Duration::from_secs;
        // Asked for 90 s; the app still says 8 s a second later.
        assert_eq!(settled((8.0, 120.0), 90.0, s(1), true), (91.0, 120.0));
        assert_eq!(settled((8.0, 120.0), 90.0, s(1), false), (90.0, 120.0));
        // Once it agrees, its own figure is used.
        assert_eq!(settled((91.4, 120.0), 90.0, s(1), true), (91.4, 120.0));
        // After the wait, whatever it says stands.
        assert_eq!(settled((8.0, 120.0), 90.0, s(7), true), (8.0, 120.0));
        // Never past the end.
        assert_eq!(settled((8.0, 120.0), 119.0, s(4), true), (120.0, 120.0));
    }

    #[test]
    fn a_cover_decodes_to_a_square_of_pixels() {
        init_com();
        // A 2 x 1 BMP: one blue pixel, one red.
        let mut bmp = vec![
            b'B', b'M', 62, 0, 0, 0, 0, 0, 0, 0, 54, 0, 0, 0, 40, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0,
            1, 0, 24, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        bmp.extend_from_slice(&[255, 0, 0, 0, 0, 255, 0, 0]);
        let art = decode_art(&bmp).expect("a BMP decodes");
        assert_eq!(art.side, 1);
        assert_eq!(art.bgra.len(), 4);
        assert_eq!(art.bgra[3], 255);
        assert!(decode_art(b"not a picture").is_none());
    }
}
