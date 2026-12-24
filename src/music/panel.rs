//! The music panel: art, title, artist, seek bar and transport buttons, plus
//! the closed island's live activity (art + equaliser) while playing.

use crate::i18n::tr;
use std::collections::VecDeque;
use std::sync::Arc;

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::SystemInformation::GetTickCount64;

use super::lyrics::{LyricLine, TrackQuery, current_line, fetch};
use super::session::MusicService;
use super::timeline::{estimate_position, steady_position};
use super::{MediaSnapshot, MusicAction, empty};
use crate::config::look::Slide;
use crate::config::{Rgba, Theme};
use crate::controls::audio::{AppVolume, Audio};
use crate::events::{AppEvent, EventSender};
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Live, Panel, PanelId};
use crate::render::image::decode_art;
use crate::ui::brand::Brands;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const ART: f32 = 122.0;
const ART_RADIUS: f32 = 10.0;
/// The brow over the picture reaches out a little at both sides.
const ART_BROW: f32 = 6.0;
/// Decoded art size (px); big enough for the panel at 200 % scaling.
const ART_DECODE_PX: u32 = 320;
const GLYPH_PLAY: char = '\u{E768}';
const GLYPH_PAUSE: char = '\u{E769}';
const GLYPH_PREV: char = '\u{E892}';
const GLYPH_NEXT: char = '\u{E893}';
const GLYPH_MUSIC: char = '\u{E8D6}';

/// Redraw interval while the wave moves or a button press fades (~30 fps).
const FRAME_MS: u32 = 33;
/// How long a pressed button's glow takes to fade.
const PRESS_MS: u64 = 260;
/// Time for the ripple in the seek line to come round.
const WAVE_PERIOD_MS: u64 = 1400;

const SEEK_GAP: f32 = 20.0;
/// The buttons under the titles: how high, how wide, and between them.
const BUTTON_H: f32 = 36.0;
const BUTTON_W: f32 = 44.0;
const PLAY_W: f32 = 64.0;
const BUTTON_GAP: f32 = 6.0;
/// Between the picture and the titles.
const TEXT_GAP: f32 = 18.0;
const CHIP_H: f32 = 18.0;
const CHIP_PAD: f32 = 7.0;
/// How much the art darkens while paused.
const PAUSED_SHADE: u8 = 0x5C;
const LYRIC_H: f32 = 44.0;
const NO_LYRICS: &str = k!("No lyrics for this track");
/// Shortest one-shot wait before the closed island redraws for the next lyric line.
const MIN_LYRIC_DELAY_MS: u32 = 150;

/// Current non-empty synced lyric line and delay (ms) until the next line timestamp.
pub fn live_lyric(lines: &[LyricLine], pos_ms: u64) -> (Option<String>, Option<u32>) {
    if lines.is_empty() {
        return (None, None);
    }
    let (lyric, search_from) = match current_line(lines, pos_ms) {
        Some(i) => {
            let text = lines[i].text.trim();
            ((!text.is_empty()).then(|| text.to_string()), i + 1)
        }
        None => (None, 0),
    };
    let next_ms = lines[search_from..]
        .iter()
        .find(|l| u64::from(l.at_ms) > pos_ms)
        .map(|next| {
            u64::from(next.at_ms)
                .saturating_sub(pos_ms)
                .clamp(u64::from(MIN_LYRIC_DELAY_MS), u64::from(u32::MAX)) as u32
        });
    (lyric, next_ms)
}

/// The note shown in place of lyrics once a lookup found none.
fn lyric_note(on: bool, lines: Option<&Vec<LyricLine>>) -> Option<&'static str> {
    (on && lines.is_some_and(|l| l.is_empty())).then_some(NO_LYRICS)
}
const ON_ACCENT: Rgba = Rgba(0x10, 0x10, 0x12, 0xFF);

fn v(x: f32, y: f32) -> windows::Foundation::Numerics::Vector2 {
    windows::Foundation::Numerics::Vector2 { x, y }
}

/// A filled polygon with softly rounded corners.
fn soft(p: &mut Painter, pts: &[windows::Foundation::Numerics::Vector2], c: Rgba) {
    p.fill_polygon(pts, c);
    let mut ring = pts.to_vec();
    ring.push(pts[0]);
    p.stroke(&ring, 2.5, c);
}

fn play_glyph(p: &mut Painter, cx: f32, cy: f32, s: f32, c: Rgba) {
    soft(p, &[v(cx - s * 0.36, cy - s * 0.5), v(cx + s * 0.5, cy), v(cx - s * 0.36, cy + s * 0.5)], c);
}

fn pause_glyph(p: &mut Painter, cx: f32, cy: f32, s: f32, c: Rgba) {
    let w = s * 0.3;
    for x in [cx - s * 0.12 - w, cx + s * 0.12] {
        p.round_rect(RectF { x, y: cy - s * 0.5, w, h: s }, 2.5, c);
    }
}

/// Where the flat sides of the two skip triangles, each `w` wide, go. A
/// triangle is heavier at its flat side, so it is their weight that is centred
/// on `cx`: with their edges centred they look off in the round light.
fn skip_sides(cx: f32, w: f32, dir: f32) -> [f32; 2] {
    let first = cx - dir * w * 5.0 / 6.0;
    [first, first + dir * w]
}

/// Two triangles pointing right (`dir` = 1) or left (`dir` = -1).
fn skip_glyph(p: &mut Painter, cx: f32, cy: f32, s: f32, dir: f32, c: Rgba) {
    let w = s * 0.5;
    let h = s * 0.62;
    for x0 in skip_sides(cx, w, dir) {
        soft(p, &[v(x0, cy - h / 2.0), v(x0 + dir * w, cy), v(x0, cy + h / 2.0)], c);
    }
}

/// How often the open panel must redraw: every frame while the wave moves
/// or a press glow fades, otherwise never.
fn frame_interval(moving: bool, press_age_ms: Option<u64>) -> Option<u32> {
    let fading = press_age_ms.is_some_and(|a| a <= PRESS_MS);
    (moving || fading).then_some(FRAME_MS)
}

/// The pressed button's glow strength, 1 at the press down to nothing.
fn press_glow(age_ms: u64) -> Option<f32> {
    (age_ms < PRESS_MS).then(|| 1.0 - age_ms as f32 / PRESS_MS as f32)
}

/// Where the travelling wave is at `now_ms`, in radians.
fn wave_phase(now_ms: u64) -> f32 {
    (now_ms % WAVE_PERIOD_MS) as f32 / WAVE_PERIOD_MS as f32 * std::f32::consts::TAU
}

/// Optimistic local change after a button press, so the panel reacts
/// before the app reports back; the next snapshot replaces it.
fn local_update(s: &mut MediaSnapshot, a: MusicAction, now: u64) {
    match a {
        MusicAction::PlayPause => {
            s.position_ms = estimate_position(s, now);
            s.updated_at_ms = now;
            s.playing = !s.playing;
        }
        MusicAction::Seek(f) => {
            s.position_ms = (f.clamp(0.0, 1.0) as f64 * s.duration_ms as f64) as u64;
            s.updated_at_ms = now;
        }
        MusicAction::Next | MusicAction::Prev => {
            s.position_ms = 0;
            s.updated_at_ms = now;
        }
        MusicAction::Switch => {}
    }
}

/// Where the art, the titles and the buttons go with the art's top at `top`:
/// the titles beside it from its top, the buttons beside it at its foot.
fn row_boxes(area: RectF, top: f32) -> (RectF, RectF, RectF) {
    let art = RectF { x: area.x + ART_BROW, y: top, w: ART, h: ART };
    let x = art.x + ART + ART_BROW + TEXT_GAP;
    let w = area.x + area.w - x;
    let ctl = RectF { x, y: top + ART - BUTTON_H, w, h: BUTTON_H };
    (art, RectF { x, y: top, w, h: ART - BUTTON_H - 8.0 }, ctl)
}

/// Dark on a light colour, white on a dark one: what reads on `c`.
fn ink_on(c: Rgba) -> Rgba {
    let lum = 0.299 * f32::from(c.0) + 0.587 * f32::from(c.1) + 0.114 * f32::from(c.2);
    if lum >= 140.0 { ON_ACCENT } else { Rgba(0xFF, 0xFF, 0xFF, 0xFF) }
}

/// A small rounded label; returns how wide it is.
fn chip(p: &mut Painter, x: f32, y: f32, label: &str, fg: Rgba, bg: Rgba) -> f32 {
    let st = TextStyle { size: 10.5, weight: 600, color: fg, align: Align::Center, ..TextStyle::default() };
    let w = p.text_width(label, &st).ceil() + 2.0 * CHIP_PAD;
    let r = RectF { x, y, w, h: CHIP_H };
    p.round_rect(r, CHIP_H / 2.0, bg);
    p.text(label, r, &st);
    w
}

/// The app it plays in and, while paused, a "Paused" label; under them the
/// title and the artist (in the accent colour).
fn draw_titles(p: &mut Painter, r: RectF, s: &MediaSnapshot, accent: Rgba, playing: bool, hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    let title = TextStyle { size: 22.0, weight: 700, color: theme.text, ..TextStyle::default() };
    let name = if s.title.is_empty() { tr("Unknown title") } else { s.title.as_str() };
    p.text(name, RectF { y: r.y + 24.0, h: 30.0, ..r }, &title);
    let artist = TextStyle { size: 14.0, color: accent, ..TextStyle::default() };
    let app = app_name(&s.app_id);
    // Browsers often send no artist: where it plays goes in its place, once.
    let (second, app_chip) = if s.artist.is_empty() { (app.as_str(), None) } else { (s.artist.as_str(), Some(app.as_str())) };
    p.text(second, RectF { y: r.y + 54.0, h: 20.0, ..r }, &artist);
    let Rgba(red, green, blue, _) = theme.text;
    let faint = Rgba(red, green, blue, 0x16);
    let mut x = r.x;
    if let Some(app) = app_chip.filter(|a| !a.is_empty()) {
        x += chip(p, x, r.y, app, theme.subtext, faint) + 6.0;
    }
    if !playing {
        let Rgba(ar, ag, ab, _) = accent;
        x += chip(p, x, r.y, tr("Paused"), accent, Rgba(ar, ag, ab, 0x26)) + 6.0;
    }
    if s.players > 1 {
        draw_players(p, x, r.y, s, accent, faint, hits);
    }
}

/// More dots than this would crowd the titles out.
const PLAYER_DOTS: usize = 6;

/// A dot for each open player, the one shown in the accent; a click shows
/// the next.
fn draw_players(p: &mut Painter, x: f32, y: f32, s: &MediaSnapshot, accent: Rgba, bg: Rgba, hits: &mut Vec<HitRegion>) {
    let n = s.players.min(PLAYER_DOTS);
    let at = s.player.min(n - 1);
    let step = 10.0;
    let pill = RectF { x, y, w: n as f32 * step + 2.0 * CHIP_PAD - 4.0, h: CHIP_H };
    p.round_rect(pill, CHIP_H / 2.0, bg);
    let off = p.theme.subtext;
    for i in 0..n {
        let (radius, color) = if i == at { (3.2, accent) } else { (2.4, off) };
        p.circle(x + CHIP_PAD + 3.0 + i as f32 * step, y + CHIP_H / 2.0, radius, color);
    }
    // Easier to hit than it looks.
    let rect = RectF { x: pill.x - 3.0, y: pill.y - 4.0, w: pill.w + 6.0, h: pill.h + 8.0 };
    p.light_as(pill, CHIP_H / 2.0);
    hits.push(HitRegion { rect, action: Action::Music(MusicAction::Switch), drag: false });
}

/// Where previous, play/pause and next go in `r`.
fn button_places(r: RectF) -> [RectF; 3] {
    let at = |x: f32, w: f32| RectF { x: r.x + x, w, ..r };
    [at(0.0, BUTTON_W), at(BUTTON_W + BUTTON_GAP, PLAY_W), at(BUTTON_W + PLAY_W + 2.0 * BUTTON_GAP, BUTTON_W)]
}

/// Previous, play/pause (a block of the accent) and next, at the left of `r`.
fn draw_controls(
    p: &mut Painter,
    r: RectF,
    playing: bool,
    accent: Rgba,
    glow: Option<(MusicAction, f32)>,
    hits: &mut Vec<HitRegion>,
) {
    let c = p.theme.text;
    let all = [MusicAction::Prev, MusicAction::PlayPause, MusicAction::Next];
    for (at, a) in button_places(r).into_iter().zip(all) {
        let (cx, cy) = (at.x + at.w / 2.0, at.y + at.h / 2.0);
        if a == MusicAction::PlayPause {
            p.round_rect(at, at.h / 2.0, accent);
        } else {
            p.round_rect(at, at.h / 2.0, Rgba(c.0, c.1, c.2, 0x18));
        }
        if let Some((_, k)) = glow.filter(|(g, _)| *g == a) {
            p.round_rect(at, at.h / 2.0, Rgba(c.0, c.1, c.2, (k * 90.0) as u8));
        }
        match a {
            MusicAction::Prev => skip_glyph(p, cx, cy, 14.0, -1.0, c),
            MusicAction::Next => skip_glyph(p, cx, cy, 14.0, 1.0, c),
            _ if playing => pause_glyph(p, cx, cy, 16.0, ink_on(accent)),
            _ => play_glyph(p, cx, cy, 15.0, ink_on(accent)),
        }
        hits.push(HitRegion { rect: at, action: Action::Music(a), drag: false });
    }
}

/// From one bar of the seek line to the next, and how wide one is.
const BAR_STEP: f32 = 4.0;
const BAR_W: f32 = 2.0;

/// How tall bar number `i` of the seek line is, 0 to 1: always the same for
/// the same bar, with a ripple going through while the music plays.
fn bar_height(i: usize, phase: Option<f32>) -> f32 {
    let x = i as f32;
    let still = 0.5 + 0.28 * (x * 0.71).sin() + 0.22 * (x * 1.93 + 0.6).sin();
    let ripple = phase.map_or(0.0, |ph| 0.18 * (x * 0.45 - ph).sin());
    (still + ripple).clamp(0.12, 1.0)
}

/// The seek line, as the theme has its sliders. The ruler: a strip of bars like a recording's, the played ones in the
/// accent, and a mark where it is now. `r.y` is the line's centre.
fn draw_seek(p: &mut Painter, r: RectF, frac: f32, phase: Option<f32>, accent: Rgba) {
    if p.look().slide != Slide::Ruler {
        return p.slider(RectF { y: r.y - 7.0, h: 14.0, ..r }, frac, accent);
    }
    const TALL: f32 = 22.0;
    let theme = p.theme.clone();
    let rest = Rgba(theme.text.0, theme.text.1, theme.text.2, 0x30);
    // Paused, the played part rests a little dimmer.
    let played = if phase.is_some() { accent } else { Rgba(accent.0, accent.1, accent.2, 0xB0) };
    let mark = r.x + (r.w - BAR_W) * frac.clamp(0.0, 1.0);
    let n = (r.w / BAR_STEP) as usize;
    for i in 0..n {
        let x = r.x + i as f32 * BAR_STEP;
        if (x - mark).abs() < BAR_STEP {
            continue;
        }
        let h = TALL * bar_height(i, phase);
        p.block(RectF { x, y: r.y - h / 2.0, w: BAR_W, h }, if x < mark { played } else { rest });
    }
    p.block(RectF { x: mark, y: r.y - TALL / 2.0 - 2.0, w: BAR_W + 0.5, h: TALL + 4.0 }, theme.text);
}

/// Lyrics kept for this many recent tracks.
const LYRICS_CACHE: usize = 20;

type TrackKey = (String, String);

/// What is left, counted in whole seconds: it changes together with the time
/// that has passed, not a moment later.
fn left_ms(duration: u64, shown: u64) -> u64 {
    (duration / 1000).saturating_sub(shown / 1000) * 1000
}

pub fn fmt_time(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// A short name for the app behind a media session (its AppUserModelID).
pub fn app_name(app_id: &str) -> String {
    let lower = app_id.to_ascii_lowercase();
    let known = [
        ("spotify", "Spotify"),
        ("chrome", "Chrome"),
        ("msedge", "Edge"),
        ("opera", "Opera"),
        ("brave", "Brave"),
        ("vivaldi", "Vivaldi"),
        ("308046b0af4a39cb", "Firefox"),
        ("firefox", "Firefox"),
        ("zunemusic", "Media Player"),
        ("applemusic", "Apple Music"),
        ("youtube", "YouTube"),
    ];
    if let Some((_, name)) = known.iter().find(|(k, _)| lower.contains(k)) {
        return (*name).to_string();
    }
    let last = app_id.rsplit(['!', '\\', '/']).next().unwrap_or(app_id);
    let stem = last.strip_suffix(".exe").or_else(|| last.strip_suffix(".EXE")).unwrap_or(last);
    let mut c = stem.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c.flat_map(|ch| ch.to_lowercase())).collect(),
        None => String::new(),
    }
}

/// The audio row of the player behind a media session, matched by program
/// name: the session's AppUserModelID names it ("Spotify.exe", "Chrome",
/// "SpotifyAB.SpotifyMusic_...!Spotify"), while a row's key is its exe path.
/// None when nothing matches, and the caller keeps the master volume.
/// While music plays, a player that isn't heard itself is skipped: its sound
/// comes from another program of its own, which only the main volume
/// reaches.
fn player_row<'a>(apps: &'a [AppVolume], app_id: &str, playing: bool) -> Option<&'a AppVolume> {
    let id = app_id.to_ascii_lowercase();
    // Firefox publishes a hash of its install path instead of its name.
    let id = if id == "308046b0af4a39cb" { "firefox".to_string() } else { id };
    let tokens: Vec<&str> = id.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
    apps.iter().filter(|a| a.active || !playing).find(|a| {
        let exe = a.key.rsplit(['\\', '/']).next().unwrap_or(&a.key).to_ascii_lowercase();
        let stem = exe.strip_suffix(".exe").unwrap_or(&exe);
        !stem.is_empty() && tokens.iter().any(|t| *t == stem || (stem.len() >= 4 && t.starts_with(stem)))
    })
}

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

pub struct MusicPanel {
    svc: MusicService,
    snap: Option<MediaSnapshot>,
    art_src: Option<Arc<Vec<u8>>>,
    art: Option<ID2D1Bitmap1>,
    art_accent: Option<Rgba>,
    /// Seek fraction while the user drags the bar.
    drag: Option<f32>,
    lyrics_on: bool,
    closed_lyrics_on: bool,
    /// Recent tracks' lyrics (empty = looked up, none found).
    lyrics: VecDeque<(TrackKey, Vec<LyricLine>)>,
    lyrics_pending: Option<TrackKey>,
    /// The last button pressed and when, for its fading glow.
    pressed: Option<(MusicAction, u64)>,
    /// The position last shown, for the track it belongs to.
    shown_pos: Option<(TrackKey, u64)>,
    /// The volume row's level and mute: the player's own when its audio
    /// session is found (`volume_key` is then its exe path), else the
    /// speakers' master volume.
    audio: Option<Audio>,
    volume: Option<(f32, bool)>,
    volume_key: Option<String>,
    volume_bar: Option<RectF>,
    over_volume: bool,
    /// For while nothing plays.
    last: Option<empty::Last>,
    places: Vec<empty::Place>,
    brands: Brands,
}

impl MusicPanel {
    pub fn new(tx: EventSender) -> Self {
        MusicPanel {
            svc: MusicService::start(tx),
            snap: None,
            art_src: None,
            art: None,
            art_accent: None,
            drag: None,
            lyrics_on: false,
            closed_lyrics_on: false,
            lyrics: VecDeque::new(),
            lyrics_pending: None,
            pressed: None,
            shown_pos: None,
            audio: None,
            volume: None,
            volume_key: None,
            volume_bar: None,
            over_volume: false,
            last: None,
            places: Vec::new(),
            brands: Brands::default(),
        }
    }

    /// Re-reads the default speaker (it may have changed) and the volume
    /// row: the followed player's own level when its session is found, so
    /// the slider moves that player and not everything; else the master.
    fn refresh_volume(&mut self) {
        self.audio = Audio::new().ok();
        self.volume_key = None;
        self.volume = self.audio.as_ref().and_then(Audio::volume);
        let row = match (&self.audio, &self.snap) {
            (Some(audio), Some(snap)) => player_row(&audio.apps(), &snap.app_id, snap.playing).map(|r| (r.level, r.muted, r.key.clone())),
            _ => None,
        };
        if let Some((level, muted, key)) = row {
            self.volume = Some((level, muted));
            self.volume_key = Some(key);
        }
    }

    /// The volume row under the play buttons: a mute button and a bar.
    fn draw_volume(&mut self, p: &mut Painter, r: RectF, accent: Rgba, hits: &mut Vec<HitRegion>) {
        let Some((level, muted)) = self.volume else {
            self.volume_bar = None;
            self.over_volume = false;
            return;
        };
        let theme = p.theme.clone();
        // Beside the buttons.
        let after = button_places(r)[2];
        let y = r.y + r.h / 2.0;
        let icon = RectF { x: after.x + after.w + 14.0, y: y - 10.0, w: 20.0, h: 20.0 };
        p.icon(crate::controls::panel::volume_glyph(level, muted), icon, 13.0, theme.subtext);
        hits.push(HitRegion { rect: icon, action: Action::ToggleMute, drag: false });
        let x = icon.x + icon.w + 8.0;
        let bar = RectF { x, y: y - 6.0, w: r.x + r.w - 2.0 - x, h: 12.0 };
        p.slider(bar, level, if muted { theme.subtext } else { accent });
        // A taller grab area than the bar; x and width must match the bar.
        let grab = RectF { y: bar.y - 5.0, h: bar.h + 10.0, ..bar };
        self.volume_bar = Some(grab);
        hits.push(HitRegion { rect: grab, action: Action::VolumeBar, drag: true });
    }

    fn apply_volume(&mut self, f: f32) {
        let f = f.clamp(0.0, 1.0);
        if let Some(a) = &self.audio {
            let done = match &self.volume_key {
                Some(key) => a.set_app_volume(key, f),
                None => a.set_volume(f),
            };
            if let Err(e) = done {
                log::debug(&format!("music volume: {e}"));
            }
        }
        if let Some(v) = &mut self.volume {
            v.0 = f;
            if f > 0.0 {
                v.1 = false;
            }
        }
    }

    fn lines_for(&self, key: &TrackKey) -> Option<&Vec<LyricLine>> {
        self.lyrics.iter().find(|(k, _)| k == key).map(|(_, l)| l)
    }

    /// Asks LRCLIB once per track, only when lyrics are turned on.
    fn maybe_fetch_lyrics(&mut self, ctx: &Ctx) {
        self.lyrics_on = ctx.cfg.music.lyrics;
        self.closed_lyrics_on = ctx.cfg.music.closed_lyrics;
        let Some(s) = &self.snap else { return };
        if !self.lyrics_on || s.title.is_empty() {
            return;
        }
        let key = (s.title.clone(), s.artist.clone());
        if self.lines_for(&key).is_some() || self.lyrics_pending.as_ref() == Some(&key) {
            return;
        }
        self.lyrics_pending = Some(key.clone());
        fetch(ctx.tx.clone(), TrackQuery { key, album: s.album.clone(), duration_ms: s.duration_ms });
    }

    /// The current and next lyric lines, when lyrics are on and known.
    fn lyric_pair(&self, s: &MediaSnapshot, pos_ms: u64) -> Option<(String, String)> {
        if !self.lyrics_on {
            return None;
        }
        let lines = self.lines_for(&(s.title.clone(), s.artist.clone()))?;
        let i = current_line(lines, pos_ms)?;
        let next = lines.get(i + 1).map(|l| l.text.clone()).unwrap_or_default();
        Some((lines[i].text.clone(), next))
    }

    /// The cover's colour, light enough for its words to read on the island.
    fn accent(&self, theme: &Theme) -> Rgba {
        self.art_accent.map_or(theme.accent, |c| crate::config::accent::readable_on(c, theme.tint))
    }

    fn update_art(&mut self, ctx: &Ctx) {
        let src = self.snap.as_ref().and_then(|s| s.art.clone());
        let same = match (&src, &self.art_src) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.art = None;
        self.art_accent = None;
        if let Some(bytes) = &src {
            match decode_art(ctx.dev, bytes, ART_DECODE_PX) {
                Ok(a) => {
                    self.art = Some(a.bitmap);
                    self.art_accent = a.accent;
                }
                Err(e) => log::debug(&format!("album art decode failed: {e}")),
            }
        }
        self.art_src = src;
    }

    /// Optimistic local update so buttons feel instant; the next snapshot
    /// from the session replaces it.
    fn apply_local(&mut self, a: MusicAction) {
        let now = now_ms();
        if !matches!(a, MusicAction::Seek(_) | MusicAction::Switch) {
            self.pressed = Some((a, now));
        }
        if let Some(s) = &mut self.snap {
            local_update(s, a, now);
        }
        // A seek or track change is a real jump: don't hold the old time.
        self.shown_pos = None;
    }

    /// Album art (or a placeholder) under a brow in the accent, wider than
    /// it; darker while paused.
    fn draw_art(&self, p: &mut Painter, art: RectF, accent: Rgba, playing: bool) {
        let theme = p.theme.clone();
        let look = p.look();
        // A record is round whatever the corners are.
        let radius = if look.disc { ART / 2.0 } else { ART_RADIUS };
        let ink = |a: u8| Rgba(theme.text.0, theme.text.1, theme.text.2, a);
        match &self.art {
            Some(bmp) => p.image(bmp, art, radius),
            _ => {
                p.round_rect(art, radius, ink(0x14));
                p.icon(GLYPH_MUSIC, art, 36.0, theme.subtext);
            }
        }
        if !playing {
            p.round_rect(art, radius, Rgba(0, 0, 0, PAUSED_SHADE));
        }
        if look.disc {
            // Its label and hole, and a ring in the song's colour.
            let (cx, cy) = (art.x + ART / 2.0, art.y + ART / 2.0);
            p.round_rect_stroke(art, radius, 3.0, accent);
            p.circle(cx, cy, 15.0, accent);
            p.circle(cx, cy, 4.0, Rgba(theme.tint.0, theme.tint.1, theme.tint.2, 0xFF));
        } else if look.brow {
            p.round_rect(RectF { x: art.x - ART_BROW, y: art.y - 2.0, w: art.w + 2.0 * ART_BROW, h: 8.0 }, 4.0, accent);
        }
    }
}

impl Panel for MusicPanel {
    fn id(&self) -> PanelId {
        PanelId::Music
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        if self.snap.is_none() {
            self.places = empty::places(ctx.dev, &ctx.cfg.music.player, ctx.cfg.taskbar.pinned.as_deref().unwrap_or_default(), ctx.cfg.music.icons_only);
        }
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.drag = None;
        self.volume_bar = None;
        self.over_volume = false;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let Some(s) = self.snap.clone() else {
            self.volume_bar = None;
            self.over_volume = false;
            return empty::draw(p, area, self.last.as_ref(), &self.places, &mut self.brands, hits);
        };
        let accent = self.accent(&theme);
        let now = now_ms();
        let key = (s.title.clone(), s.artist.clone());
        let last = self.shown_pos.as_ref().filter(|(k, _)| *k == key).map(|(_, p)| *p);
        let pos = steady_position(last, estimate_position(&s, now), s.playing);
        let lyric = self.lyric_pair(&s, pos);
        let note = lyric_note(self.lyrics_on, self.lines_for(&key));
        self.shown_pos = Some((key, pos));
        let block = ART + SEEK_GAP + 26.0 + if lyric.is_some() || note.is_some() { LYRIC_H } else { 0.0 };
        let top = (area.y + (area.h - block) / 2.0).max(area.y).round();
        let (art, text, ctl) = row_boxes(area, top);
        let phase = s.playing.then(|| wave_phase(now));
        self.draw_art(p, art, accent, s.playing);
        draw_titles(p, text, &s, accent, s.playing, hits);
        let glow = self.pressed.and_then(|(a, at)| press_glow(now.saturating_sub(at)).map(|k| (a, k)));
        draw_controls(p, ctl, s.playing, accent, glow, hits);
        self.draw_volume(p, ctl, accent, hits);

        let duration = s.duration_ms;
        let frac = match (self.drag, duration) {
            (Some(f), _) => f,
            (None, 0) => 0.0,
            (None, d) => pos as f32 / d as f32,
        };
        let seek_y = art.y + ART + SEEK_GAP;
        draw_seek(p, RectF { x: area.x, y: seek_y, w: area.w, h: 0.0 }, frac, phase, accent);
        if duration > 0 && !s.no_seek {
            hits.push(HitRegion {
                rect: RectF { x: area.x, y: seek_y - 12.0, w: area.w, h: 24.0 },
                action: Action::Music(MusicAction::Seek(0.0)),
                drag: true,
            });
        }
        let times = RectF { x: area.x, y: seek_y + 13.0, w: area.w, h: 18.0 };
        let mono = TextStyle { size: 12.0, weight: 600, color: theme.subtext, ..TextStyle::default() };
        if duration > 0 {
            let shown_ms = (frac.clamp(0.0, 1.0) as f64 * duration as f64) as u64;
            p.text(&fmt_time(shown_ms), times, &mono);
            let rem = format!("-{}", fmt_time(left_ms(duration, shown_ms)));
            p.text(&rem, times, &TextStyle { align: Align::Right, ..mono });
        } else {
            let left = if pos > 0 { fmt_time(pos) } else { "--:--".into() };
            p.text(&left, times, &mono);
            p.text("--:--", times, &TextStyle { align: Align::Right, ..mono });
            let hint = TextStyle { size: 11.5, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
            p.text(tr("Player doesn't report progress"), times, &hint);
        }

        if let Some((cur, next)) = lyric {
            let y = times.y + 24.0;
            let st = TextStyle { size: 14.0, weight: 700, color: theme.text, align: Align::Center, ..TextStyle::default() };
            p.text(&cur, RectF { x: area.x, y, w: area.w, h: 20.0 }, &st);
            let nx = TextStyle { size: 12.0, weight: 400, color: theme.subtext, ..st };
            p.text(&next, RectF { x: area.x, y: y + 20.0, w: area.w, h: 18.0 }, &nx);
        } else if let Some(n) = note {
            let st = TextStyle { size: 12.0, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
            p.text(tr(n), RectF { x: area.x, y: times.y + 32.0, w: area.w, h: 18.0 }, &st);
        }
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        match a {
            Action::Listen(i) => {
                if let Some(place) = self.places.get(*i) {
                    crate::controls::system::open(&place.target);
                    ctx.tx.send(AppEvent::CloseIsland);
                }
                false
            }
            Action::Music(m) => {
                self.drag = None;
                self.svc.act(*m);
                self.apply_local(*m);
                true
            }
            Action::SeekPreview(f) => {
                self.drag = Some(f.clamp(0.0, 1.0));
                true
            }
            Action::SetVolume(f) => {
                self.apply_volume(*f);
                true
            }
            Action::ToggleMute => {
                if let (Some(a), Some(v)) = (&self.audio, &mut self.volume) {
                    let m = !v.1;
                    let done = match &self.volume_key {
                        Some(key) => a.set_app_mute(key, m),
                        None => a.set_speaker_mute(m),
                    };
                    match done {
                        Ok(()) => v.1 = m,
                        Err(e) => log::debug(&format!("music mute: {e}")),
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::Media(snap) => {
                let before = std::mem::replace(&mut self.snap, snap.clone());
                if let (Some(s), None) = (before, snap) {
                    self.last = Some(empty::Last { title: s.title, artist: s.artist, art: self.art.clone() });
                    self.places = empty::places(ctx.dev, &ctx.cfg.music.player, ctx.cfg.taskbar.pinned.as_deref().unwrap_or_default(), ctx.cfg.music.icons_only);
                }
                self.update_art(ctx);
                self.maybe_fetch_lyrics(ctx);
                self.refresh_volume();
                true
            }
            AppEvent::Volume { level, muted, .. } => {
                // The master volume moved; the row shows the player's own
                // level when it has one, and that did not change.
                if self.volume_key.is_some() {
                    false
                } else {
                    self.volume = Some((*level, *muted));
                    self.snap.is_some()
                }
            }
            AppEvent::ConfigChanged => {
                self.maybe_fetch_lyrics(ctx);
                self.snap.is_some()
            }
            AppEvent::Lyrics { key, lines } => {
                if self.lyrics_pending.as_ref() == Some(key) {
                    self.lyrics_pending = None;
                }
                if self.lyrics.len() >= LYRICS_CACHE {
                    self.lyrics.pop_front();
                }
                self.lyrics.push_back((key.clone(), lines.clone()));
                true
            }
            _ => false,
        }
    }

    fn on_hover(&mut self, x: f32, y: f32) {
        self.over_volume = self.volume_bar.is_some_and(|r| r.contains(x, y));
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        if !self.over_volume || delta == 0 {
            return false;
        }
        let Some((cur, _)) = self.volume else { return false };
        let next = step_volume(cur, delta);
        self.apply_volume(next);
        true
    }

    fn tick_ms(&self) -> Option<u32> {
        let moving = self.snap.as_ref().is_some_and(|s| s.playing && s.duration_ms > 0);
        let age = self.pressed.map(|(_, at)| now_ms().saturating_sub(at));
        frame_interval(moving, age)
    }

    fn live(&self) -> Option<Live> {
        let s = self.snap.as_ref()?;
        if !s.playing {
            return None;
        }
        let (lyric, next_lyric_ms) = if self.lyrics_on && self.closed_lyrics_on {
            let pos = estimate_position(s, now_ms());
            self.lines_for(&(s.title.clone(), s.artist.clone()))
                .map(|lines| live_lyric(lines, pos))
                .unwrap_or((None, None))
        } else {
            (None, None)
        };
        Some(Live {
            art: self.art.clone(),
            color: self.art_accent.unwrap_or(Rgba(0xFF, 0xFF, 0xFF, 0xFF)),
            playing: true,
            title: s.title.clone(),
            artist: s.artist.clone(),
            lyric,
            next_lyric_ms,
        })
    }
}

/// One wheel detent (`120`) moves the music volume by 2% (matching `taskbar::VOLUME_PER_NOTCH`).
const VOLUME_WHEEL_STEP: f32 = 0.02;

fn step_volume(current: f32, delta: i32) -> f32 {
    (current + (delta as f32 / 120.0) * VOLUME_WHEEL_STEP).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::painter::shot;

    #[test]
    fn no_lyrics_note_shows_only_after_a_lookup_found_none() {
        let line = LyricLine { at_ms: 0, text: "la".into() };
        assert_eq!(lyric_note(true, Some(&Vec::new())), Some(NO_LYRICS));
        assert_eq!(lyric_note(true, Some(&vec![line])), None);
        assert_eq!(lyric_note(true, None), None);
        assert_eq!(lyric_note(false, Some(&Vec::new())), None);
    }

    #[test]
    fn live_lyric_handles_before_first_mid_track_instrumental_and_last_line() {
        let l = |at_ms, text: &str| LyricLine { at_ms, text: text.into() };
        let lines = [
            l(5_000, "First line"),
            l(9_000, "   "),
            l(12_000, "Second line"),
            l(15_000, "Final line"),
        ];
        // Empty input yields nothing.
        assert_eq!(live_lyric(&[], 1_000), (None, None));
        // Before first timestamp: no line yet, one-shot wait until first line.
        assert_eq!(live_lyric(&lines, 2_000), (None, Some(3_000)));
        // Exact boundary on first line: shows line and exact wait to next.
        assert_eq!(live_lyric(&lines, 5_000), (Some("First line".into()), Some(4_000)));
        // Very close to next boundary: wait is clamped to MIN_LYRIC_DELAY_MS.
        assert_eq!(live_lyric(&lines, 8_950), (Some("First line".into()), Some(MIN_LYRIC_DELAY_MS)));
        // Empty/whitespace instrumental line falls back to None while still scheduling next.
        assert_eq!(live_lyric(&lines, 9_500), (None, Some(2_500)));
        // Last line has no next boundary.
        assert_eq!(live_lyric(&lines, 15_000), (Some("Final line".into()), None));
        assert_eq!(live_lyric(&lines, 25_000), (Some("Final line".into()), None));
    }

    #[test]
    fn closed_island_live_lyric_requires_both_flags_and_playing() {
        let mut m = playing();
        // Disabled by default (closed_lyrics_on == false): no lyric or timer.
        let live = m.live().expect("playing");
        assert_eq!(live.lyric, None);
        assert_eq!(live.next_lyric_ms, None);

        // Both flags on while playing: populates current lyric and delay to next line.
        m.closed_lyrics_on = true;
        let live = m.live().expect("playing");
        assert_eq!(live.lyric.as_deref(), Some("And the lights come on below"));
        assert!(live.next_lyric_ms.is_some());

        // Main lyrics flag off: clears closed lyric even if closed_lyrics_on is true.
        m.lyrics_on = false;
        let live = m.live().expect("playing");
        assert_eq!(live.lyric, None);
        assert_eq!(live.next_lyric_ms, None);

        // Paused: live() itself is None.
        m.lyrics_on = true;
        m.snap.as_mut().unwrap().playing = false;
        assert!(m.live().is_none());
    }

    #[test]
    fn redraws_fast_only_while_playing_or_a_press_fades() {
        assert_eq!(frame_interval(true, None), Some(FRAME_MS));
        assert_eq!(frame_interval(false, None), None);
        assert_eq!(frame_interval(false, Some(50)), Some(FRAME_MS));
        assert_eq!(frame_interval(false, Some(PRESS_MS + 1)), None);
    }

    #[test]
    fn press_glow_fades_out() {
        assert_eq!(press_glow(0), Some(1.0));
        let mid = press_glow(PRESS_MS / 2).unwrap();
        assert!(mid > 0.0 && mid < 1.0);
        assert_eq!(press_glow(PRESS_MS), None);
    }

    #[test]
    fn wave_phase_advances_with_time() {
        assert!(wave_phase(100) != wave_phase(400));
        assert!((0.0..std::f32::consts::TAU).contains(&wave_phase(123_456)));
    }

    #[test]
    fn skipping_restarts_the_bar_at_once() {
        for a in [MusicAction::Next, MusicAction::Prev] {
            let mut s = MediaSnapshot {
                playing: true,
                position_ms: 90_000,
                duration_ms: 200_000,
                updated_at_ms: 1_000,
                rate: 1.0,
                ..Default::default()
            };
            local_update(&mut s, a, 5_000);
            assert_eq!(estimate_position(&s, 5_000), 0);
        }
    }

    #[test]
    fn time_formats_as_minutes_and_hours() {
        // Both change at the same moment.
        assert_eq!((left_ms(10_700, 2_999), left_ms(10_700, 3_000), left_ms(0, 5)), (8_000, 7_000, 0));
        assert_eq!(fmt_time(0), "0:00");
        assert_eq!(fmt_time(187_400), "3:07");
        assert_eq!(fmt_time(3_725_000), "1:02:05");
    }

    #[test]
    fn app_names_are_friendly() {
        assert_eq!(app_name("Spotify.exe"), "Spotify");
        assert_eq!(app_name("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
        assert_eq!(app_name("Chrome"), "Chrome");
        assert_eq!(app_name("Opera.exe"), "Opera");
        assert_eq!(app_name("MSEdge"), "Edge");
        assert_eq!(app_name("308046B0AF4A39CB"), "Firefox");
        assert_eq!(app_name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), "Media Player");
        assert_eq!(app_name("vlc.exe"), "Vlc");
    }

    #[test]
    fn the_player_row_is_found_by_program_name() {
        let app = |key: &str| AppVolume { key: key.into(), name: String::new(), level: 0.5, muted: false, active: true };
        let apps = vec![app(r"c:\apps\Spotify.exe"), app(r"c:\apps\chrome.exe"), app(r"c:\apps\msedge.exe"), app(r"c:\apps\firefox.exe")];
        let key = |id| player_row(&apps, id, true).map(|r| r.key.as_str());
        assert_eq!(key("Spotify.exe"), Some(r"c:\apps\Spotify.exe"));
        assert_eq!(key("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), Some(r"c:\apps\Spotify.exe"));
        assert_eq!(key("Chrome"), Some(r"c:\apps\chrome.exe"));
        assert_eq!(key("MSEdge"), Some(r"c:\apps\msedge.exe"));
        assert_eq!(key("308046B0AF4A39CB"), Some(r"c:\apps\firefox.exe"));
        assert_eq!(key("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), None);
        assert_eq!(key(""), None);
    }

    #[test]
    fn a_playing_player_that_is_silent_itself_leaves_the_slider_on_the_main_volume() {
        let app = |active| AppVolume { key: r"c:\apps\Spotifast.exe".into(), name: String::new(), level: 0.5, muted: false, active };
        // Its sound comes from another program of its own: only the main volume changes it.
        assert!(player_row(&[app(false)], "Spotifast.exe", true).is_none());
        assert!(player_row(&[app(true)], "Spotifast.exe", true).is_some());
        // Paused, nothing is heard from anyone: its own row stays.
        assert!(player_row(&[app(false)], "Spotifast.exe", false).is_some());
    }

    fn playing() -> MusicPanel {
        let (tx, _rx) = EventSender::new(Default::default());
        let mut m = MusicPanel::new(tx);
        m.snap = Some(MediaSnapshot {
            app_id: String::new(),
            title: "Evening over the hills".into(),
            artist: "The Paper Lanterns".into(),
            album: "Slow Roads".into(),
            playing: true,
            position_ms: 83_000,
            duration_ms: 214_000,
            updated_at_ms: now_ms(),
            rate: 1.0,
            art: None,
            no_seek: false,
            player: 0,
            players: 1,
        });
        m.art_accent = Some(Rgba(0xFF, 0xA8, 0x8C, 0xFF));
        m.volume = Some((0.62, false));
        m.lyrics_on = true;
        let line = |at_ms, text: &str| LyricLine { at_ms, text: text.into() };
        m.lyrics.push_back((("Evening over the hills".into(), "The Paper Lanterns".into()), vec![line(80_000, "And the lights come on below"), line(88_000, "One by one by one")]));
        m
    }

    #[test]
    fn a_player_that_cant_seek_has_no_bar_to_drag() {
        let seek_bars = |no_seek: bool| {
            let mut m = playing();
            if let Some(s) = m.snap.as_mut() {
                s.no_seek = no_seek;
            }
            let mut n = 0;
            shot::tab(PanelId::Music, |p, area, hits| {
                m.draw(p, area, hits);
                n = hits.iter().filter(|h| matches!(h.action, Action::Music(MusicAction::Seek(_)))).count();
            });
            n
        };
        assert_eq!(seek_bars(false), 1, "a player that seeks: the bar can be dragged");
        assert_eq!(seek_bars(true), 0, "one that can't (#244): the bar only shows where it is");
    }

    #[test]
    fn several_players_can_be_switched_between() {
        let switches = |players: usize| {
            let mut m = playing();
            if let Some(s) = m.snap.as_mut() {
                (s.player, s.players) = (players - 1, players);
            }
            let mut n = 0;
            shot::tab(PanelId::Music, |p, area, hits| {
                m.draw(p, area, hits);
                n = hits.iter().filter(|h| h.action == Action::Music(MusicAction::Switch)).count();
            });
            n
        };
        assert_eq!([switches(1), switches(2), switches(9)], [0, 1, 1]);
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_music_players() {
        let mut m = playing();
        if let Some(s) = m.snap.as_mut() {
            (s.app_id, s.player, s.players, s.playing) = ("Spotify.exe".into(), 1, 3, false);
        }
        shot::tab(PanelId::Music, |p, area, hits| {
            m.art = Some(shot::landscape(p, 320, 320, 0));
            m.draw(p, area, hits);
        });
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_music() {
        let mut m = playing();
        shot::tab(PanelId::Music, |p, area, hits| {
            m.art = Some(shot::landscape(p, 320, 320, 0));
            m.draw(p, area, hits);
        });
    }

    #[test]
    fn the_titles_and_buttons_stay_beside_the_art_at_any_width() {
        for w in [470.0, 518.0, 640.0, 760.0] {
            let area = RectF { x: 16.0, y: 46.0, w, h: 260.0 };
            let (art, text, ctl) = row_boxes(area, 60.0);
            assert!(text.x >= art.x + art.w + 16.0 && text.x + text.w <= area.x + area.w, "{w}");
            assert!(text.y + text.h < ctl.y && ctl.y + ctl.h == art.y + art.h, "{w}");
            let next = button_places(ctl)[2];
            // The volume has room after them.
            assert!(area.x + area.w - next.x - next.w >= 110.0, "{w}");
        }
    }

    #[test]
    fn the_light_covers_the_play_button_and_no_other() {
        let area = RectF { x: 0.0, y: 0.0, w: 500.0, h: 260.0 };
        shot::take("music-light", 500, 260, |p| {
            let mut hits = Vec::new();
            p.keep_shapes();
            let ctl = row_boxes(area, 0.0).2;
            draw_controls(p, ctl, true, p.theme.accent, None, &mut hits);
            let shapes = p.take_shapes();
            let play = button_places(ctl)[1];
            let (light, _) = crate::ui::hover::target(&hits, &shapes, area, play.x + 5.0, play.y + 5.0).unwrap();
            assert_eq!(light, play);
            assert!(hits.iter().all(|h| h.rect == light || h.rect.x + h.rect.w <= light.x || h.rect.x >= light.x + light.w));
        });
    }

    #[test]
    fn the_play_button_icon_reads_on_light_and_dark_colours() {
        assert_eq!(ink_on(Rgba(0xFF, 0xA8, 0x8C, 0xFF)), ON_ACCENT);
        assert_eq!(ink_on(Rgba(0x2B, 0xE4, 0xEA, 0xFF)), ON_ACCENT);
        assert_eq!(ink_on(Rgba(0x5A, 0x2D, 0x82, 0xFF)), Rgba(0xFF, 0xFF, 0xFF, 0xFF));
    }

    #[test]
    fn the_weight_of_the_skip_icons_is_in_the_middle_of_their_light() {
        for dir in [-1.0, 1.0] {
            // A triangle's weight is a third of the way from its flat side.
            let weight = skip_sides(100.0, 9.0, dir).iter().map(|x| x + dir * 3.0).sum::<f32>() / 2.0;
            assert!((weight - 100.0).abs() < 0.001, "{dir}: {weight}");
        }
    }

    #[test]
    fn the_seek_bars_ripple_while_playing_and_stand_still_when_paused() {
        let all = |ph| (0..130).map(|i| bar_height(i, ph)).collect::<Vec<_>>();
        assert_eq!(all(None), all(None));
        assert_ne!(all(Some(0.4)), all(Some(2.1)));
        assert!(all(Some(0.4)).iter().chain(&all(None)).all(|h| (0.12..=1.0).contains(h)));
    }

    #[test]
    fn step_volume_moves_by_two_percent_per_notch_and_clamps() {
        assert!((step_volume(0.50, 120) - 0.52).abs() < 1e-6);
        assert!((step_volume(0.50, -120) - 0.48).abs() < 1e-6);
        assert!((step_volume(0.50, 60) - 0.51).abs() < 1e-6);
        assert_eq!(step_volume(0.01, -120), 0.0);
        assert_eq!(step_volume(0.99, 120), 1.0);
    }

    #[test]
    fn scrolling_over_the_music_volume_bar_changes_and_unmutes_volume() {
        let mut m = playing();
        m.volume = Some((0.50, true));
        m.volume_bar = Some(RectF { x: 100.0, y: 60.0, w: 120.0, h: 22.0 });
        // Outside the volume bar: wheel does nothing.
        m.on_hover(10.0, 10.0);
        assert!(!m.on_wheel(120));
        assert_eq!(m.volume, Some((0.50, true)));
        // Inside the volume bar: scroll up raises level and unmutes.
        m.on_hover(150.0, 70.0);
        assert!(m.on_wheel(120));
        let (lvl, muted) = m.volume.unwrap();
        assert!((lvl - 0.52).abs() < 1e-6);
        assert!(!muted);
        // Fractional scroll down works and clamps at 0.0.
        assert!(m.on_wheel(-60));
        assert!((m.volume.unwrap().0 - 0.51).abs() < 1e-6);
        m.volume = Some((0.01, false));
        assert!(m.on_wheel(-120));
        assert_eq!(m.volume.unwrap().0, 0.0);
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_music_long_title_paused() {
        let mut m = playing();
        if let Some(s) = m.snap.as_mut() {
            s.title = "Evening over the hills (the long version, live)".into();
            s.playing = false;
            s.app_id = "Spotify.exe".into();
        }
        shot::tab_as("tab-music-paused", PanelId::Music, |p, area, hits| {
            m.art = Some(shot::landscape(p, 320, 320, 0));
            m.draw(p, area, hits);
        });
    }

    /// The wave once round, a picture every 40 ms. It goes by the clock, so
    /// each waits a whole round and those 40 ms.
    #[test]
    #[ignore = "for scripts/film.py; takes a minute"]
    fn film_music() {
        // As in the app: the music service needs COM on the thread that drops it.
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
        let mut m = playing();
        let start = std::time::Instant::now();
        for i in 0..(WAVE_PERIOD_MS / 40) {
            let at = std::time::Duration::from_millis(i * (WAVE_PERIOD_MS + 40));
            std::thread::sleep(at.saturating_sub(start.elapsed()));
            shot::tab_as(&format!("film-music-{i:03}"), PanelId::Music, |p, area, hits| {
                m.art = Some(shot::landscape(p, 320, 320, 0));
                m.snap.as_mut().unwrap().updated_at_ms = now_ms();
                m.draw(p, area, hits);
            });
        }
    }
}
