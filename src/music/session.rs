//! Media sessions from Windows' media controls (GSMTC): every app that shows
//! up in the Windows volume flyout — browser tabs, Spotify, media players.
//!
//! All WinRT work happens on threadpool/MTA threads; the UI thread only gets
//! `AppEvent::Media` snapshots and calls `act` for buttons (non-blocking).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackControls as Controls,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount64};
use windows::core::Result;

use super::timeline::{ART_RETRIES, Closed, STOP_MS, SessionState, Silence, art_retry_due, choose, choose_art, is_player, next_look, silence};
use super::{MediaSnapshot, MusicAction, Player};
use crate::events::{AppEvent, EventSender};
use crate::log;

/// The player the island follows (`music.player`); "" = the usual rule.
static PLAYER: Mutex<String> = Mutex::new(String::new());
/// Apps never shown (`music.hidden`).
static HIDDEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Every player that had a session since Browline started, for Settings.
static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// The running service, so a new choice shows at once.
static LIVE: Mutex<Option<Weak<Shared>>> = Mutex::new(None);

/// Follows `player` ("" = the one playing) and leaves the `hidden` apps out,
/// from now on.
pub fn follow(player: &str, hidden: &[String]) {
    let mut changed = false;
    if let Ok(mut p) = PLAYER.lock() {
        changed |= *p != player;
        *p = player.to_string();
    }
    if let Ok(mut h) = HIDDEN.lock() {
        changed |= *h != hidden;
        *h = hidden.to_vec();
    }
    let live = LIVE.lock().ok().and_then(|l| l.clone());
    if let (true, Some(weak)) = (changed, live) {
        in_background(weak, |_| ());
    }
}

/// Does something with the sessions on a thread of its own, then reads them
/// all again.
fn in_background(weak: Weak<Shared>, what: impl FnOnce(&mut State) + Send + 'static) {
    let spawned = std::thread::Builder::new().name("music-do".into()).spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let Some(shared) = weak.upgrade() else { return };
        if let Ok(mut st) = shared.state.lock() {
            what(&mut st);
        }
        drop(shared);
        refresh(&weak);
    });
    if let Err(e) = spawned {
        log::debug(&format!("music: {e}"));
    }
}

/// The players seen with music since Browline started, oldest first.
pub fn players_seen() -> Vec<String> {
    SEEN.lock().map(|s| s.clone()).unwrap_or_default()
}

/// Largest thumbnail we read (bytes); art is small, this guards odd sources.
const MAX_ART_BYTES: u32 = 4 * 1024 * 1024;
const TICKS_PER_MS: i64 = 10_000;

struct Tracked {
    key: u32,
    session: Session,
    still_since: u64,
    closed: Option<Closed>,
    id: String,
    playing: bool,
    last_active_ms: u64,
    /// What it plays, and whether that may have changed since it was read.
    title: String,
    stale: Arc<AtomicBool>,
    tokens: [i64; 3],
}

#[derive(Default)]
struct State {
    manager: Option<Manager>,
    sessions: Vec<Tracked>,
    /// The track the picture is for.
    art_key: Option<(String, String)>,
    art: Option<Arc<Vec<u8>>>,
    /// The last track's picture: a browser gives it a little longer.
    art_before: Option<Arc<Vec<u8>>>,
    /// Late-art lookups made for this track, and whether one is on its way.
    art_tries: u8,
    art_pending: bool,
    last_sent: Option<Option<MediaSnapshot>>,
    /// The player switched to by hand, and when.
    hand: Option<(Session, u64)>,
    /// The last number given to a session.
    last_key: u32,
    /// Apps whose closed session went away, and when: some make a new one
    /// for the same paused song.
    closed_ids: Vec<(String, u64)>,
    players_sent: Vec<Player>,
    /// A look at a later time is on its way.
    waiting: bool,
}

/// How long a new, silent session still counts as the closed one's.
const SAME_CLOSED_MS: u64 = 10_000;

/// Wait between looks for art that arrives after the title.
const ART_RETRY_MS: u64 = 700;

/// The session buttons act on, kept apart so the UI never waits on `State`.
#[derive(Default)]
struct Shown {
    session: Option<Session>,
    start_ticks: i64,
    duration_ms: u64,
}

struct Shared {
    tx: EventSender,
    state: Mutex<State>,
    shown: Mutex<Shown>,
}

pub struct MusicService {
    shared: Arc<Shared>,
}

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

/// Converts a WinRT DateTime (100 ns since 1601, same as FILETIME) to tick ms.
fn datetime_to_tick_ms(universal: i64) -> u64 {
    let ft = unsafe { GetSystemTimeAsFileTime() };
    let now_ft = ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64;
    let now = now_ms();
    if universal <= 0 || universal > now_ft {
        return now;
    }
    now.saturating_sub(((now_ft - universal) / TICKS_PER_MS) as u64)
}

impl MusicService {
    pub fn start(tx: EventSender) -> Self {
        let shared = Arc::new(Shared { tx, state: Mutex::new(State::default()), shown: Mutex::new(Shown::default()) });
        let weak = Arc::downgrade(&shared);
        if let Ok(mut live) = LIVE.lock() {
            *live = Some(weak.clone());
        }
        let spawned = std::thread::Builder::new().name("music".into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if let Err(e) = init(&weak) {
                log::debug(&format!("media sessions unavailable: {e}"));
            }
        });
        if let Err(e) = spawned {
            log::debug(&format!("music thread failed: {e}"));
        }
        MusicService { shared }
    }

    /// Sends a button press to the shown session. Never blocks the caller.
    pub fn act(&self, a: MusicAction) {
        // A test must never touch what the user listens to.
        if cfg!(test) {
            return;
        }
        let weak = Arc::downgrade(&self.shared);
        // By its number: one that has just gone away is simply not found.
        match a {
            MusicAction::Pick(key) => {
                return in_background(weak, move |st| {
                    if let Some(t) = st.sessions.iter().find(|t| t.key == key) {
                        st.hand = Some((t.session.clone(), now_ms()));
                    }
                });
            }
            MusicAction::Close(key) => {
                return in_background(weak, move |st| {
                    if let Some(t) = st.sessions.iter_mut().find(|t| t.key == key) {
                        t.closed = Some(Closed { at: now_ms(), silent: !t.playing });
                        if t.playing {
                            hush(&t.session);
                        }
                    }
                });
            }
            MusicAction::Undo { key, play } => {
                return in_background(weak, move |st| {
                    let Some(t) = st.sessions.iter_mut().find(|t| t.key == key) else { return };
                    t.closed = None;
                    st.hand = Some((t.session.clone(), now_ms()));
                    if play && let Err(e) = t.session.TryPlayAsync() {
                        log::debug(&format!("music, undo: {e}"));
                    }
                });
            }
            _ => {}
        }
        let Ok(shown) = self.shared.shown.lock() else { return };
        let Some(s) = &shown.session else { return };
        let r = match a {
            MusicAction::PlayPause => s.TryTogglePlayPauseAsync().map(drop),
            MusicAction::Next => s.TrySkipNextAsync().map(drop),
            MusicAction::Prev => s.TrySkipPreviousAsync().map(drop),
            MusicAction::Seek(f) => {
                let ms = (f.clamp(0.0, 1.0) as f64 * shown.duration_ms as f64) as i64;
                s.TryChangePlaybackPositionAsync(shown.start_ticks + ms * TICKS_PER_MS).map(drop)
            }
            _ => return,
        };
        if let Err(e) = r {
            log::debug(&format!("media action failed: {e}"));
        }
    }
}

/// Asks a player to be silent. Its app, window and tab stay as they are.
fn hush(s: &Session) {
    let can = s.GetPlaybackInfo().and_then(|i| i.Controls()).ok();
    let offers = |f: fn(&Controls) -> Result<bool>| can.as_ref().and_then(|c| f(c).ok()) == Some(true);
    let asked = match silence(offers(Controls::IsPauseEnabled), offers(Controls::IsStopEnabled), offers(Controls::IsPlayPauseToggleEnabled)) {
        Silence::Pause | Silence::Try => s.TryPauseAsync(),
        Silence::Stop => s.TryStopAsync(),
        Silence::Toggle => s.TryTogglePlayPauseAsync(),
    };
    if let Err(e) = asked {
        log::debug(&format!("music, close: {e}"));
    }
}

impl Drop for MusicService {
    fn drop(&mut self) {
        if let Ok(mut st) = self.shared.state.lock() {
            for t in st.sessions.drain(..) {
                unsubscribe(&t);
            }
            if let Some(m) = st.manager.take() {
                drop(m);
            }
        }
    }
}

fn init(weak: &Weak<Shared>) -> Result<()> {
    let manager = Manager::RequestAsync()?.join()?;
    let w = weak.clone();
    manager.SessionsChanged(&TypedEventHandler::new(move |_, _| {
        refresh(&w);
        Ok(())
    }))?;
    let w = weak.clone();
    manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        refresh(&w);
        Ok(())
    }))?;
    if let Some(shared) = weak.upgrade() {
        if let Ok(mut st) = shared.state.lock() {
            st.manager = Some(manager);
        }
    }
    refresh(weak);
    Ok(())
}

fn subscribe(session: &Session, weak: &Weak<Shared>, stale: &Arc<AtomicBool>) -> [i64; 3] {
    let stale = stale.clone();
    let mk = || {
        let w = weak.clone();
        move || refresh(&w)
    };
    let a = mk();
    let b = mk();
    let c = mk();
    [
        session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            stale.store(true, Ordering::Relaxed);
            a();
            Ok(())
        })),
        session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            b();
            Ok(())
        })),
        session.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
            c();
            Ok(())
        })),
    ]
    .map(|r| r.unwrap_or(0))
}

fn unsubscribe(t: &Tracked) {
    let [a, b, c] = t.tokens;
    let _ = t.session.RemoveMediaPropertiesChanged(a);
    let _ = t.session.RemovePlaybackInfoChanged(b);
    let _ = t.session.RemoveTimelinePropertiesChanged(c);
}

fn is_playing(s: &Session) -> bool {
    s.GetPlaybackInfo().and_then(|p| p.PlaybackStatus()).map(|st| st == Status::Playing).unwrap_or(false)
}

/// What it plays, for the list of players: read only when it changed.
fn read_title(t: &mut Tracked) {
    if t.stale.swap(false, Ordering::Relaxed) {
        t.title = t.session.TryGetMediaPropertiesAsync().and_then(|a| a.join()).and_then(|p| p.Title()).map(|h| h.to_string_lossy()).unwrap_or_default();
    }
}

/// Re-reads all sessions, picks one, and sends a snapshot if anything changed.
fn refresh(weak: &Weak<Shared>) {
    let Some(shared) = weak.upgrade() else { return };
    let Ok(mut st) = shared.state.lock() else { return };
    let Some(manager) = st.manager.clone() else { return };
    let now = now_ms();

    // Sync the tracked list with the manager's sessions.
    let list: Vec<Session> = manager.GetSessions().map(|v| v.into_iter().collect()).unwrap_or_default();
    st.closed_ids.retain(|(_, at)| now.saturating_sub(*at) < SAME_CLOSED_MS);
    let mut kept = Vec::with_capacity(list.len());
    let mut old = std::mem::take(&mut st.sessions);
    for s in list {
        let t = match old.iter().position(|t| t.session == s) {
            Some(i) => old.swap_remove(i),
            None => {
                let stale = Arc::new(AtomicBool::new(true));
                let id = s.SourceAppUserModelId().map(|h| h.to_string_lossy()).unwrap_or_default();
                st.last_key += 1;
                let again = st.closed_ids.iter().any(|(c, _)| *c == id);
                Tracked {
                    key: st.last_key,
                    // Found silent: nobody has just paused it.
                    still_since: 0,
                    closed: again.then_some(Closed { at: now, silent: true }),
                    id,
                    tokens: subscribe(&s, weak, &stale),
                    session: s,
                    playing: false,
                    last_active_ms: now,
                    title: String::new(),
                    stale,
                }
            }
        };
        kept.push(t);
    }
    for gone in &old {
        unsubscribe(gone);
        if gone.closed.is_some() {
            st.closed_ids.push((gone.id.clone(), now));
        }
    }
    for t in &mut kept {
        let playing = is_playing(&t.session);
        if playing && !t.playing {
            t.last_active_ms = now;
        } else if t.playing && !playing {
            t.still_since = now;
        }
        t.playing = playing;
        t.closed = t.closed.and_then(|c| c.next(playing, now));
    }
    // They keep their order, whatever Windows' list does.
    kept.sort_by_key(|t| t.key);
    kept.iter_mut().for_each(read_title);
    st.sessions = kept;
    if let Ok(mut seen) = SEEN.lock() {
        for t in &st.sessions {
            if !t.id.is_empty() && !seen.iter().any(|s| s.eq_ignore_ascii_case(&t.id)) {
                seen.push(t.id.clone());
            }
        }
    }

    let current = manager.GetCurrentSession().ok().and_then(|s| st.sessions.iter().position(|t| t.session == s));
    let hidden = HIDDEN.lock().map(|h| h.clone()).unwrap_or_default();
    let is_hidden = |id: &str| hidden.iter().any(|h| h.eq_ignore_ascii_case(id));
    let states: Vec<SessionState> = st
        .sessions
        .iter()
        .map(|t| SessionState {
            id: t.id.clone(),
            playing: t.playing,
            last_active_ms: t.last_active_ms,
            player: is_player(&t.id),
            still_since: t.still_since,
            away: t.closed.is_some() || is_hidden(&t.id),
        })
        .collect();
    let player = PLAYER.lock().map(|p| p.clone()).unwrap_or_default();
    let hand = st.hand.as_ref().and_then(|(s, since)| Some((st.sessions.iter().position(|t| t.session == *s)?, *since)));
    let pick = choose(&states, hand, &player, current, now);
    if hand.map(|(i, _)| i) != pick {
        st.hand = None;
    }
    let players: Vec<Player> = st
        .sessions
        .iter()
        .filter(|t| !is_hidden(&t.id))
        .map(|t| Player { key: t.key, app_id: t.id.clone(), title: t.title.clone(), playing: t.playing, closed: t.closed.is_some() })
        .collect();
    let players_changed = st.players_sent != players;
    if players_changed {
        st.players_sent = players.clone();
    }
    // A closed one that doesn't stop is looked at again as well.
    let stopping = st.sessions.iter().filter_map(|t| t.closed.filter(|c| !c.silent)).map(|c| c.at + STOP_MS).min();
    let later = next_look(&states, now).into_iter().chain(stopping).min().filter(|_| !std::mem::replace(&mut st.waiting, true));

    let built = pick.and_then(|i| snapshot(&mut st, i));
    if let Ok(mut shown) = shared.shown.lock() {
        *shown = match (&built, pick) {
            (Some((s, start_ticks)), Some(i)) => Shown {
                session: Some(st.sessions[i].session.clone()),
                start_ticks: *start_ticks,
                duration_ms: s.duration_ms,
            },
            _ => Shown::default(),
        };
    }
    let snap = built.map(|(s, _)| s);
    let retry = snap.is_some() && wants_art_retry(&mut st);
    let changed = st.last_sent.as_ref() != Some(&snap);
    if changed {
        st.last_sent = Some(snap.clone());
    }
    drop(st);
    if players_changed {
        shared.tx.send(AppEvent::Players(players));
    }
    if let Some(at) = later {
        let w = weak.clone();
        let spawned = std::thread::Builder::new().name("music-later".into()).spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(at.saturating_sub(now) + 20));
            in_background(w, |st| st.waiting = false);
        });
        if let Err(e) = spawned {
            log::debug(&format!("music, later: {e}"));
        }
    }
    if changed {
        shared.tx.send(AppEvent::Media(snap));
    }
    if retry {
        let w = weak.clone();
        let spawned = std::thread::Builder::new().name("music-art".into()).spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(ART_RETRY_MS));
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if let Some(shared) = w.upgrade()
                && let Ok(mut st) = shared.state.lock()
            {
                st.art_pending = false;
            }
            refresh(&w);
        });
        if let Err(e) = spawned {
            log::debug(&format!("art retry thread failed: {e}"));
            if let Ok(mut st) = shared.state.lock() {
                st.art_pending = false;
            }
        }
    }
}

/// Counts a late-art lookup for the shown track, one at a time.
fn wants_art_retry(st: &mut State) -> bool {
    let due = !st.art_pending && art_retry_due(st.art_tries);
    if due {
        st.art_tries += 1;
        st.art_pending = true;
    }
    due
}

/// Apple Music for Windows puts "Artist — Album" in the artist and leaves
/// the album empty, which hides the song from the lyrics search. Only spaced
/// em or en dashes split it, so a name like "AC-DC" stays whole.
const APPLE_MUSIC_ID: &str = "applemusic";
const APPLE_SEPARATORS: [&str; 2] = [" \u{2014} ", " \u{2013} "];

/// The artist and album, told apart when the app ran them together.
fn artist_and_album(app_id: &str, artist: &str, album: &str) -> (String, String) {
    let whole = (artist.to_string(), album.to_string());
    if !album.is_empty() || !app_id.to_ascii_lowercase().contains(APPLE_MUSIC_ID) {
        return whole;
    }
    APPLE_SEPARATORS
        .iter()
        .find_map(|sep| artist.split_once(sep))
        .map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))
        .filter(|(a, _)| !a.is_empty())
        .unwrap_or(whole)
}

/// Extracts (position_ms, duration_ms, start_ticks) from GSMTC timeline ticks,
/// falling back to MinSeekTime/MaxSeekTime when a player leaves EndTime at 0.
fn parse_timeline(start: i64, end: i64, min_seek: i64, max_seek: i64, pos: i64) -> (u64, u64, i64) {
    let (origin, finish) = if end > start {
        (start, end)
    } else if max_seek > min_seek {
        (min_seek, max_seek)
    } else if max_seek > 0 {
        (0, max_seek)
    } else {
        (start, end)
    };
    let pos_ms = ((pos - origin).max(0) / TICKS_PER_MS) as u64;
    let dur_ms = ((finish - origin).max(0) / TICKS_PER_MS) as u64;
    (pos_ms, dur_ms, origin)
}

fn snapshot(st: &mut State, i: usize) -> Option<(MediaSnapshot, i64)> {
    let t = &st.sessions[i];
    let props = t.session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let title = props.Title().map(|h| h.to_string_lossy()).unwrap_or_default();
    let artist = props.Artist().map(|h| h.to_string_lossy()).unwrap_or_default();
    let album = props.AlbumTitle().map(|h| h.to_string_lossy()).unwrap_or_default();
    let (artist, album) = artist_and_album(&t.id, &artist, &album);
    let info = t.session.GetPlaybackInfo().ok();
    let raw_rate = info.as_ref().and_then(|p| p.PlaybackRate().ok()).and_then(|r| r.Value().ok()).unwrap_or(1.0);
    let rate = if raw_rate.is_finite() && raw_rate > 0.0 { raw_rate } else { 1.0 };
    // Only a clear no: a player that doesn't say keeps a bar to drag.
    let no_seek = info.as_ref().and_then(|p| p.Controls().ok()).and_then(|c| c.IsPlaybackPositionEnabled().ok()) == Some(false);
    let (position_ms, duration_ms, start_ticks, updated_at_ms) = match t.session.GetTimelineProperties() {
        Ok(tl) => {
            let start = tl.StartTime().map(|d| d.duration).unwrap_or(0);
            let end = tl.EndTime().map(|d| d.duration).unwrap_or(0);
            let min_seek = tl.MinSeekTime().map(|d| d.duration).unwrap_or(0);
            let max_seek = tl.MaxSeekTime().map(|d| d.duration).unwrap_or(0);
            let pos = tl.Position().map(|d| d.duration).unwrap_or(0);
            let upd = tl.LastUpdatedTime().map(|d| d.universal_time).unwrap_or(0);
            let (pos_ms, dur_ms, origin) = parse_timeline(start, end, min_seek, max_seek, pos);
            (pos_ms, dur_ms, origin, datetime_to_tick_ms(upd))
        }
        Err(_) => (0, 0, 0, now_ms()),
    };
    let playing = t.playing;
    let (app_id, player) = (t.id.clone(), t.key);

    let key = (title.clone(), artist.clone());
    if st.art_key.as_ref() != Some(&key) {
        st.art_before = st.art.take().or(st.art_before.take());
        st.art_key = Some(key);
        st.art_tries = 0;
    }
    // Apps often send the title first and the thumbnail a moment later, so
    // it is read again until the last late look.
    if st.art_tries <= ART_RETRIES {
        let settled = st.art_tries == ART_RETRIES && !st.art_pending;
        let read = read_thumbnail(&props).map(Arc::new);
        st.art = choose_art(read, st.art.take(), st.art_before.as_ref(), settled);
        if settled {
            st.art_tries += 1;
        }
    }
    Some((
        MediaSnapshot {
            app_id,
            title,
            artist,
            album,
            playing,
            position_ms,
            duration_ms,
            updated_at_ms,
            rate,
            art: st.art.clone(),
            no_seek,
            player,
        },
        start_ticks,
    ))
}

fn read_thumbnail(props: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties) -> Option<Vec<u8>> {
    let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > MAX_ART_BYTES as u64 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    let n = reader.LoadAsync(size as u32).ok()?.join().ok()?;
    let mut buf = vec![0u8; n as usize];
    reader.ReadBytes(&mut buf).ok()?;
    Some(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPLE: &str = "AppleInc.AppleMusicWin_nzyj5cx40ttqa!App";

    #[test]
    fn timeline_falls_back_to_seek_bounds_when_end_time_is_zero() {
        assert_eq!(parse_timeline(0, 0, 0, 180_000 * TICKS_PER_MS, 45_000 * TICKS_PER_MS), (45_000, 180_000, 0));
        assert_eq!(parse_timeline(10 * TICKS_PER_MS, 100 * TICKS_PER_MS, 0, 0, 40 * TICKS_PER_MS), (30, 90, 10 * TICKS_PER_MS));
        assert_eq!(parse_timeline(0, 0, 0, 0, 0), (0, 0, 0));
    }

    #[test]
    fn apple_music_artist_and_album_are_told_apart() {
        // Apple Music for Windows sends "Artist — Album" as the artist and
        // leaves the album empty.
        let got = artist_and_album(APPLE, "Queen \u{2014} A Night at the Opera", "");
        assert_eq!(got, ("Queen".to_string(), "A Night at the Opera".to_string()));
        let got = artist_and_album(APPLE, "Queen \u{2013} Jazz", "");
        assert_eq!(got, ("Queen".to_string(), "Jazz".to_string()));
    }

    #[test]
    fn other_artists_and_apps_are_left_as_they_are() {
        let keep = |id: &str, a: &str, b: &str| artist_and_album(id, a, b) == (a.to_string(), b.to_string());
        assert!(keep(APPLE, "AC-DC", ""));
        assert!(keep(APPLE, "Queen \u{2014} Live", "Live Killers"));
        assert!(keep("Spotify.exe", "Queen \u{2014} Jazz", ""));
    }
}
