//! The music panel: art, title, artist, seek bar and transport buttons, plus
//! the closed island's live activity (art + equaliser) while playing.

use crate::i18n::{tr, trf};
use std::collections::VecDeque;
use std::sync::Arc;

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::SystemInformation::GetTickCount64;

use super::lyrics::{LyricLine, TrackQuery, current_line, fetch};
use super::session::MusicService;
use super::timeline::{estimate_position, steady_position};
use super::row::{self, Row, Undo, Who, Zone};
use super::{MediaSnapshot, MusicAction, Player, empty};
use crate::config::look::Slide;
use crate::config::{Rgba, Theme};
use crate::controls::audio::{AppVolume, Audio};
use crate::lookup::Lookup;
use crate::events::{AppEvent, EventSender};
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Live, Panel, PanelId};
use crate::render::image::decode_art;
use crate::ui::brand::Brands;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

/// The cover, beside its titles, over the seek line.
const ART: f32 = 88.0;
const ART_RADIUS: f32 = 14.0;
/// The brow over the picture reaches out a little at both sides.
const ART_BROW: f32 = 4.0;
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

/// From the cover to the middle of the seek line, and on to the times.
const SEEK_GAP: f32 = 24.0;
const TIMES_GAP: f32 = 10.0;
const TIMES_H: f32 = 16.0;
/// The row along the bottom: how high, how wide its buttons, and between them.
const BUTTON_H: f32 = 40.0;
const BUTTON_W: f32 = 48.0;
const PLAY_W: f32 = 64.0;
const BUTTON_GAP: f32 = 8.0;
/// Between the cover and the titles.
const TEXT_GAP: f32 = 14.0;
/// Between the song's half and the other one, with a line in the middle.
const HALVES_GAP: f32 = 32.0;
/// From one lyric line to the next, and how far a line of two reaches.
const LYRIC_STEP: f32 = 24.0;
const LYRIC_WRAP: f32 = 18.0;
/// How long the lyrics take to move on by a line.
const LYRIC_MOVE_MS: u64 = 320;
/// Two lengths this close are the same recording's.
const SAME_LENGTH_MS: u64 = 1_500;
/// The rows of the list of players.
const PLAYER_H: f32 = 40.0;
const PLAYER_GAP: f32 = 6.0;
/// How much the art darkens while paused.
const PAUSED_SHADE: u8 = 0x5C;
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

/// How much of a song has played, and when its ring has moved enough to be
/// drawn again: a hundredth of it, but at most once a second.
fn played(pos_ms: u64, duration_ms: u64) -> Option<(f32, u32)> {
    (duration_ms > 0).then(|| ((pos_ms as f32 / duration_ms as f32).min(1.0), (duration_ms / 100).clamp(1_000, 5_000) as u32))
}

/// The note shown in place of lyrics once a lookup found none.
fn lyric_note(on: bool, lines: Option<&Vec<LyricLine>>) -> Option<&'static str> {
    (on && lines.is_some_and(|l| l.is_empty())).then_some(NO_LYRICS)
}
const ON_ACCENT: Rgba = Rgba(0x10, 0x10, 0x12, 0xFF);

fn v(x: f32, y: f32) -> windows::Foundation::Numerics::Vector2 {
    windows::Foundation::Numerics::Vector2 { x, y }
}

/// What a click on the song does, at the foot of its cover.
fn draw_open_tip(p: &mut Painter, art: RectF, app: &str) {
    let words = trf("Open {}", &[&app]);
    let white = Rgba(0xFF, 0xFF, 0xFF, 0xFF);
    let st = TextStyle { size: 11.0, weight: 600, color: white, align: Align::Center, ..TextStyle::default() };
    let b = RectF { x: art.x + 4.0, y: art.y + art.h - 26.0, w: art.w - 8.0, h: 22.0 };
    let (w, room) = (p.text_width(&words, &st), b.w - 10.0);
    let size = if w > room { (st.size * room / w * 0.97).max(8.0) } else { st.size };
    p.round_rect(b, b.h / 2.0, Rgba(0x12, 0x12, 0x14, 0xE0));
    p.text(&words, RectF { x: b.x + 5.0, w: room, ..b }, &TextStyle { size, ..st });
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
        _ => {}
    }
}

/// Where things go in a tab's area.
struct Places {
    art: RectF,
    text: RectF,
    /// The seek line; `y` is its middle.
    seek: RectF,
    /// The lyrics or the players, if there are any.
    side: Option<RectF>,
    /// The row along the bottom.
    row: RectF,
}

/// The song at the left with its seek line under it, the lyrics or the players
/// at the right, and one row of buttons along the bottom.
fn places(area: RectF, halves: bool, brow: bool) -> Places {
    let row = RectF { y: area.y + area.h - BUTTON_H, h: BUTTON_H, ..area };
    let top = RectF { h: area.h - BUTTON_H - 12.0, ..area };
    let half = ((area.w - HALVES_GAP) / 2.0).floor();
    let song = if halves { RectF { w: half, ..top } } else { top };
    let block = ART + SEEK_GAP + TIMES_GAP + TIMES_H;
    let y = (top.y + (top.h - block) / 2.0).max(top.y).round();
    let art = RectF { x: song.x + if brow { ART_BROW } else { 0.0 }, y, w: ART, h: ART };
    let x = art.x + ART + TEXT_GAP;
    Places {
        art,
        text: RectF { x, y, w: song.x + song.w - x, h: ART },
        seek: RectF { x: song.x, y: y + ART + SEEK_GAP, w: song.w, h: 0.0 },
        side: halves.then_some(RectF { x: area.x + area.w - half, w: half, ..top }),
        row,
    }
}

/// Dark on a light colour, white on a dark one: what reads on `c`.
pub fn ink_on(c: Rgba) -> Rgba {
    let lum = 0.299 * f32::from(c.0) + 0.587 * f32::from(c.1) + 0.114 * f32::from(c.2);
    if lum >= 140.0 { ON_ACCENT } else { Rgba(0xFF, 0xFF, 0xFF, 0xFF) }
}

/// The title, on two lines if it needs them, and the artist in the accent.
/// The first line leaves `corner` free.
fn draw_titles(p: &mut Painter, r: RectF, corner: f32, s: &MediaSnapshot, accent: Rgba) {
    let title = TextStyle { size: 20.0, weight: 600, color: p.theme.text, ..TextStyle::default() };
    let name = if s.title.is_empty() { tr("Unknown title") } else { s.title.as_str() };
    let app = app_name(&s.app_id);
    // Browsers often send no artist: where it plays goes in its place.
    let second = if s.artist.is_empty() { app.as_str() } else { s.artist.as_str() };
    let (first, rest) = two_lines(p, name, r.w - corner, &title);
    let h = if rest.is_some() { 48.0 } else { 24.0 } + 22.0;
    let y = (r.y + (r.h - h) / 2.0).round();
    p.text(first, RectF { y, h: 24.0, w: r.w - corner, ..r }, &title);
    if let Some(rest) = rest {
        p.text(rest, RectF { y: y + 23.0, h: 24.0, ..r }, &title);
    }
    p.text(second, RectF { y: y + h - 18.0, h: 18.0, ..r }, &TextStyle { size: 12.5, color: accent, ..TextStyle::default() });
}

/// `s` cut between two words, if it is wider than `w` and can be: as much on
/// the first line as fits.
fn two_lines<'a>(p: &Painter, s: &'a str, w: f32, st: &TextStyle) -> (&'a str, Option<&'a str>) {
    if p.text_width(s, st) <= w {
        return (s, None);
    }
    let cut = s.match_indices(' ').map(|(i, _)| i).take_while(|i| p.text_width(&s[..*i], st) <= w).last();
    match cut {
        Some(i) if i > 0 => (&s[..i], Some(s[i..].trim_start())),
        _ => (s, None),
    }
}

/// The accent with less of it, for things at rest.
fn soften(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// How bright a lyric line is that is `n` lines away from the one being sung.
fn lyric_alpha(n: usize) -> u8 {
    match n {
        0 => 0xFF,
        1 => 0x8C,
        2 => 0x5C,
        _ => 0x34,
    }
}

/// The lyrics around the line being sung (`at`; `None` before the first), that
/// one bright in the middle. `since` is how long it has been sung: they move
/// on by a line softly.
fn draw_lyrics(p: &mut Painter, r: RectF, lines: &[LyricLine], at: Option<usize>, since: u64) {
    let c = p.theme.text;
    let now = TextStyle { size: 15.0, weight: 600, color: c, ..TextStyle::default() };
    // A line that would be cut at the edge fades away before it gets there.
    let other = |n: usize, y: f32| {
        let room = (y - 10.0 - r.y).min(r.y + r.h - y - 10.0);
        let seen = (1.0 + room / (LYRIC_STEP / 2.0)).clamp(0.0, 1.0);
        TextStyle { size: 12.5, weight: 400, color: soften(c, (f32::from(lyric_alpha(n)) * seen * seen * seen) as u8), ..TextStyle::default() }
    };
    let word = |i: usize| match lines[i].text.trim() {
        "" => "\u{266A}",
        t => t,
    };
    let left = 1.0 - (since as f32 / LYRIC_MOVE_MS as f32).min(1.0);
    let shift = if at.is_some() { left * left * left * LYRIC_STEP } else { 0.0 };
    let mid = r.y + r.h / 2.0 + shift;
    p.push_clip(r);
    // The middle of the line above, and of the one below.
    let (mut up, mut down) = (mid - LYRIC_STEP, mid + LYRIC_STEP);
    if let Some(i) = at {
        // A little smaller before its end is cut off.
        let fits = |size: f32| {
            let st = TextStyle { size, ..now.clone() };
            two_lines(p, word(i), r.w, &st).1.is_none_or(|rest| p.text_width(rest, &st) <= r.w)
        };
        let size = [15.0, 14.0, 13.0].into_iter().find(|s| fits(*s)).unwrap_or(13.0);
        let now = TextStyle { size, ..now.clone() };
        let (first, rest) = two_lines(p, word(i), r.w, &now);
        let half = if rest.is_some() { LYRIC_WRAP / 2.0 } else { 0.0 };
        p.text(first, RectF { y: mid - half - 11.0, h: 22.0, ..r }, &now);
        if let Some(rest) = rest {
            p.text(rest, RectF { y: mid + half - 11.0, h: 22.0, ..r }, &now);
        }
        up -= half;
        down += half;
    } else {
        down = mid;
    }
    let from = at.map_or(0, |i| i + 1);
    for (n, i) in (0..at.unwrap_or(0)).rev().enumerate() {
        if up < r.y - LYRIC_STEP {
            break;
        }
        p.text(word(i), RectF { y: up - 10.0, h: 20.0, ..r }, &other(n + 1, up));
        up -= LYRIC_STEP;
    }
    for (n, i) in (from..lines.len()).enumerate() {
        if down > r.y + r.h + LYRIC_STEP {
            break;
        }
        p.text(word(i), RectF { y: down - 10.0, h: 20.0, ..r }, &other(n + 1, down));
        down += LYRIC_STEP;
    }
    p.pop_clip();
}

/// Where each of `n` players goes in the list: under each other, in two
/// columns when they are too many, and never too small to hit.
fn player_places(r: RectF, n: usize) -> Vec<RectF> {
    let fit = |columns: usize| {
        let rows = n.div_ceil(columns).max(1) as f32;
        ((r.h + PLAYER_GAP) / rows - PLAYER_GAP).min(PLAYER_H)
    };
    let columns = if fit(1) >= 34.0 { 1 } else { 2 };
    let (h, w) = (fit(columns), (r.w - (columns - 1) as f32 * PLAYER_GAP) / columns as f32);
    let rows = n.div_ceil(columns).max(1) as f32;
    let top = r.y + (r.h - rows * (h + PLAYER_GAP) + PLAYER_GAP) / 2.0;
    (0..n)
        .map(|i| RectF { x: r.x + (i % columns) as f32 * (w + PLAYER_GAP), y: top + (i / columns) as f32 * (h + PLAYER_GAP), w, h })
        .collect()
}

/// Three small bars, `k` as large as usual, for a player that plays.
pub fn sound_bars(p: &mut Painter, cx: f32, cy: f32, k: f32, c: Rgba) {
    for (i, h) in [7.0, 12.0, 9.0].into_iter().enumerate() {
        p.round_rect(RectF { x: cx + (i as f32 * 4.0 - 5.5) * k, y: cy - h * k / 2.0, w: 3.0 * k, h: h * k }, 1.5 * k, c);
    }
}

/// One line of the list: an open player, or a site to go to.
enum Listed<'a> {
    Player(&'a Player),
    Site(super::open::Site),
}

/// The list: every open player, the one shown lit, and the sites that found
/// no place in the row. A click shows another; its x stops and hides it.
struct List<'a> {
    all: Vec<Listed<'a>>,
    shown: Option<u32>,
    over: Option<Zone>,
    accent: Rgba,
}

impl List<'_> {
    fn draw(&self, p: &mut Painter, r: RectF, brands: &mut Brands, hits: &mut Vec<HitRegion>, zones: &mut Vec<(RectF, Zone)>) {
        const LOGO: f32 = 20.0;
        let (theme, accent) = (p.theme.clone(), self.accent);
        let name = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
        let small = TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() };
        for (at, one) in player_places(r, self.all.len()).into_iter().zip(&self.all) {
            let radius = at.h / 2.0;
            let on = matches!(one, Listed::Player(pl) if self.shown == Some(pl.key));
            p.round_rect(at, radius, if on { soften(accent, 0x30) } else { soften(theme.text, 0x10) });
            if on {
                p.round_rect_stroke(at, radius, 1.0, soften(accent, 0xA0));
            }
            let logo = RectF { x: at.x + 12.0, y: at.y + (at.h - LOGO) / 2.0, w: LOGO, h: LOGO };
            let mark = RectF { x: at.x + at.w - 34.0, w: 32.0, ..at };
            let pointed = matches!((self.over, one), (Some(Zone::Listed(k) | Zone::ListedClose(k)), Listed::Player(pl)) if k == pl.key);
            // In two columns the name needs the room more than the mark.
            let narrow = at.w < 170.0;
            let logo = RectF { x: at.x + if narrow { 9.0 } else { 12.0 }, ..logo };
            let end = if narrow && !pointed { at.x + at.w - 10.0 } else { mark.x - 4.0 };
            let x = logo.x + LOGO + if narrow { 7.0 } else { 10.0 };
            let text = RectF { x, w: end - x, ..at };
            let pl = match one {
                Listed::Player(pl) => pl,
                Listed::Site(s) => {
                    row::logo(p, brands, logo, Ok(*s));
                    p.text(s.name(), text, &name);
                    hits.push(HitRegion { rect: at, action: Action::Music(MusicAction::Site(*s)), drag: false });
                    continue;
                }
            };
            row::logo(p, brands, logo, Err(&pl.app_id));
            let mid = at.y + at.h / 2.0;
            let app = app_name(&pl.app_id);
            let closing = self.over == Some(Zone::ListedClose(pl.key));
            if closing {
                p.text(tr("Stop and hide"), text, &name);
            } else if pl.title.is_empty() {
                p.text(&app, text, &name);
            } else {
                p.text(&pl.title, RectF { y: mid - 15.5, h: 16.0, ..text }, &name);
                p.text(&app, RectF { y: mid + 0.5, h: 14.0, ..text }, &small);
            }
            hits.push(HitRegion { rect: at, action: Action::Music(MusicAction::Pick(pl.key)), drag: false });
            zones.push((at, Zone::Listed(pl.key)));
            zones.push((mark, Zone::ListedClose(pl.key)));
            // What it is doing at the end; pointed at, its x.
            let ink = if on { accent } else { theme.subtext };
            if pointed {
                row::draw_x(p, mark, closing);
                hits.push(HitRegion { rect: mark, action: Action::Music(MusicAction::Close(pl.key)), drag: false });
            } else if narrow {
                if pl.playing {
                    let (cx, cy) = (logo.x + LOGO, logo.y + LOGO);
                    p.circle(cx, cy, 6.5, accent);
                    sound_bars(p, cx, cy, 0.52, ink_on(accent));
                }
            } else if pl.playing {
                sound_bars(p, mark.x + 16.0, mid, 1.0, ink);
            } else {
                pause_glyph(p, mark.x + 16.0, mid, 11.0, ink);
            }
        }
    }
}

/// Where previous, play/pause and next go: in the middle of the row.
fn button_places(r: RectF) -> [RectF; 3] {
    let x = r.x + ((r.w - 2.0 * BUTTON_W - PLAY_W - 2.0 * BUTTON_GAP) / 2.0).round();
    let at = |by: f32, w: f32| RectF { x: x + by, w, ..r };
    [at(0.0, BUTTON_W), at(BUTTON_W + BUTTON_GAP, PLAY_W), at(BUTTON_W + PLAY_W + 2.0 * BUTTON_GAP, BUTTON_W)]
}

/// Previous, play/pause (in the accent) and next.
fn draw_controls(p: &mut Painter, r: RectF, playing: bool, accent: Rgba, glow: Option<(MusicAction, f32)>, hits: &mut Vec<HitRegion>) {
    let c = p.theme.text;
    let all = [MusicAction::Prev, MusicAction::PlayPause, MusicAction::Next];
    for (at, a) in button_places(r).into_iter().zip(all) {
        let (cx, cy) = (at.x + at.w / 2.0, at.y + at.h / 2.0);
        let ground = if a == MusicAction::PlayPause { accent } else { soften(c, 0x16) };
        p.round_rect(at, at.h / 2.0, ground);
        if let Some((_, k)) = glow.filter(|(g, _)| *g == a) {
            p.round_rect(at, at.h / 2.0, soften(c, (k * 90.0) as u8));
        }
        match a {
            MusicAction::Prev => skip_glyph(p, cx, cy, 15.0, -1.0, c),
            MusicAction::Next => skip_glyph(p, cx, cy, 15.0, 1.0, c),
            _ if playing => pause_glyph(p, cx, cy, 17.0, ink_on(accent)),
            _ => play_glyph(p, cx, cy, 16.0, ink_on(accent)),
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
    if let Some(site) = super::open::Site::of_app(app_id) {
        return site.name().to_string();
    }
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
    /// The picture is only the player's logo.
    art_logo: bool,
    /// Seek fraction while the user drags the bar.
    drag: Option<f32>,
    lyrics_on: bool,
    closed_lyrics_on: bool,
    /// The list of players, opened or closed by hand.
    list: Option<bool>,
    /// Recent tracks' lyrics (empty = looked up, none found).
    lyrics: VecDeque<(TrackKey, u64, Vec<LyricLine>)>,
    lyrics_pending: Option<(TrackKey, u64)>,
    /// The last button pressed and when, for its fading glow.
    pressed: Option<(MusicAction, u64)>,
    /// The position last shown, for the track it belongs to.
    shown_pos: Option<(TrackKey, u64)>,
    /// The volume row's level and mute: the player's own when its audio
    /// session is found (`volume_key` is then its exe path), else the
    /// speakers' master volume.
    audio: Option<Audio>,
    /// Asks how loud everything is; Windows can take a while to say.
    sounds: Lookup<Sounds>,
    volume: Option<(f32, bool)>,
    volume_key: Option<String>,
    volume_bar: Option<RectF>,
    over_volume: bool,
    /// The open players, and their buttons and the sites', each in its place
    /// for as long as the tab is open.
    players: Vec<Player>,
    row: Vec<Option<Who>>,
    open: bool,
    /// What changes when it is pointed at, the topmost last, and which of
    /// them is.
    zones: Vec<(RectF, Zone)>,
    over: Option<Zone>,
    undo: Option<Undo>,
    /// For while nothing plays.
    last: Option<empty::Last>,
    places: Vec<empty::Place>,
    ask_places: Option<Lookup<Vec<empty::Place>>>,
    /// What those were found for: the followed player, the pins, no names.
    places_for: Arc<std::sync::Mutex<(String, Vec<String>, bool)>>,
    /// When light last went over the resting glasses.
    glint: Option<u64>,
    brands: Brands,
}

/// The speakers' level and mute, and each app's.
type Sounds = (Option<(f32, bool)>, Vec<AppVolume>);

fn sounds() -> Sounds {
    Audio::new().map_or((None, Vec::new()), |a| (a.volume(), a.apps()))
}

impl MusicPanel {
    pub fn new(tx: EventSender) -> Self {
        let told = tx.clone();
        MusicPanel {
            sounds: Lookup::start("music-volume", sounds, move || told.send(AppEvent::Sounds)),
            svc: MusicService::start(tx),
            snap: None,
            art_src: None,
            art: None,
            art_accent: None,
            art_logo: false,
            drag: None,
            lyrics_on: false,
            closed_lyrics_on: false,
            list: None,
            lyrics: VecDeque::new(),
            lyrics_pending: None,
            pressed: None,
            shown_pos: None,
            audio: None,
            volume: None,
            volume_key: None,
            volume_bar: None,
            over_volume: false,
            players: Vec::new(),
            row: Vec::new(),
            open: false,
            zones: Vec::new(),
            over: None,
            undo: None,
            ask_places: None,
            places_for: Default::default(),
            last: None,
            places: Vec::new(),
            glint: None,
            brands: Brands::default(),
        }
    }

    /// Re-reads the default speaker (it may have changed) and the volume
    /// row: the followed player's own level when its session is found, so
    /// the slider moves that player and not everything; else the master.
    /// Shows the level that was read last, for the player shown now.
    fn show_volume(&mut self) {
        let Some((speakers, apps)) = self.sounds.known() else { return };
        let row = self.snap.as_ref().and_then(|s| player_row(&apps, &s.app_id, s.playing));
        self.volume = row.map(|r| (r.level, r.muted)).or(speakers);
        self.volume_key = row.map(|r| r.key.clone());
    }

    /// To set a level with.
    fn audio(&mut self) -> Option<&Audio> {
        // The tests turn made-up music, not this PC's speakers.
        if self.audio.is_none() && !cfg!(test) {
            self.audio = Audio::new().ok();
        }
        self.audio.as_ref()
    }

    /// At the right of the row: a mute button and the volume.
    fn draw_volume(&mut self, p: &mut Painter, r: RectF, accent: Rgba, hits: &mut Vec<HitRegion>) {
        let Some((level, muted)) = self.volume else {
            self.volume_bar = None;
            self.over_volume = false;
            return;
        };
        let theme = p.theme.clone();
        let after = button_places(r)[2];
        let y = r.y + r.h / 2.0;
        // The icon as easy to hit as the buttons.
        let icon = RectF { x: after.x + after.w + BUTTON_GAP, w: 36.0, ..r };
        p.icon(crate::controls::panel::volume_glyph(level, muted), icon, 15.0, theme.subtext);
        p.light_as(RectF { y: y - 18.0, h: 36.0, ..icon }, 18.0);
        hits.push(HitRegion { rect: icon, action: Action::ToggleMute, drag: false });
        let x = icon.x + icon.w + 4.0;
        let bar = RectF { x, y: y - 7.0, w: r.x + r.w - x, h: 14.0 };
        p.slider(bar, level, if muted { theme.subtext } else { accent });
        // A taller grab area than the bar; x and width must match the bar.
        let grab = RectF { y: bar.y - 10.0, h: bar.h + 20.0, ..bar };
        self.volume_bar = Some(grab);
        hits.push(HitRegion { rect: grab, action: Action::VolumeBar, drag: true });
    }

    fn apply_volume(&mut self, f: f32) {
        let f = f.clamp(0.0, 1.0);
        let key = self.volume_key.clone();
        if let Some(a) = self.audio() {
            let done = match &key {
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

    /// The lines found for this track at this length: a browser gives the
    /// title first and, for a moment, still the last video's length.
    fn lines_for(&self, key: &TrackKey, duration_ms: u64) -> Option<&Vec<LyricLine>> {
        self.lyrics.iter().find(|(k, d, _)| k == key && d.abs_diff(duration_ms) <= SAME_LENGTH_MS).map(|(_, _, l)| l)
    }

    /// Asks LRCLIB once per track, only when lyrics are turned on. Without a
    /// length (a live stream) nothing could be in time.
    fn maybe_fetch_lyrics(&mut self, ctx: &Ctx) {
        self.lyrics_on = ctx.cfg.music.lyrics;
        self.closed_lyrics_on = ctx.cfg.music.closed_lyrics;
        let Some(s) = &self.snap else { return };
        if !self.lyrics_on || s.title.is_empty() || s.duration_ms == 0 {
            return;
        }
        let key = (s.title.clone(), s.artist.clone());
        let asked = self.lyrics_pending.as_ref().is_some_and(|(k, d)| *k == key && d.abs_diff(s.duration_ms) <= SAME_LENGTH_MS);
        if asked || self.lines_for(&key, s.duration_ms).is_some() {
            return;
        }
        self.lyrics_pending = Some((key.clone(), s.duration_ms));
        fetch(ctx.tx.clone(), TrackQuery { key, album: s.album.clone(), duration_ms: s.duration_ms });
    }

    /// The song's lyrics, when they are on and known.
    fn lyrics_of(&self, s: &MediaSnapshot) -> Option<&Vec<LyricLine>> {
        self.lines_for(&(s.title.clone(), s.artist.clone()), s.duration_ms).filter(|l| self.lyrics_on && !l.is_empty())
    }

    /// The open players that can be chosen.
    fn choosable(&self) -> impl Iterator<Item = &Player> {
        self.players.iter().filter(|p| !p.closed)
    }

    /// Whether the list of players stands in the right half: as chosen, or
    /// while there is nothing else to show there.
    fn lists_players(&self) -> bool {
        self.list.unwrap_or_else(|| self.choosable().count() > 1 && self.snap.as_ref().is_some_and(|s| self.lyrics_of(s).is_none()))
    }

    /// The buttons for who is open now; while the tab is, nobody moves.
    fn set_row(&mut self) {
        let undo = self.undo.map(|u| u.key).filter(|k| self.players.iter().any(|p| p.key == *k && p.closed));
        let wanted = row::wanted(&self.players, undo);
        if !self.open {
            self.row.clear();
        }
        row::settle(&mut self.row, &wanted);
    }

    /// Looks for where music can be started, on a thread of its own.
    fn find_places(&mut self, ctx: &Ctx) {
        if let Ok(mut what) = self.places_for.lock() {
            *what = (ctx.cfg.music.player.clone(), ctx.cfg.taskbar.pinned.clone().unwrap_or_default(), ctx.cfg.music.icons_only);
        }
        let (what, tx) = (self.places_for.clone(), ctx.tx.clone());
        let read = move || {
            let (player, pinned, icons_only) = what.lock().map(|w| w.clone()).unwrap_or_default();
            empty::places(&player, &pinned, icons_only)
        };
        self.ask_places.get_or_insert_with(|| Lookup::start("music-places", read, move || tx.send(AppEvent::MusicPlaces))).ask();
    }

    /// Stops a player and takes it out of the row at once; what Windows then
    /// says about it follows.
    fn close(&mut self, key: u32, now: u64) {
        let Some(p) = self.players.iter_mut().find(|p| p.key == key && !p.closed) else { return };
        self.undo = Some(Undo { key, play: p.playing, until: now + row::UNDO_MS });
        p.closed = true;
        self.set_row();
        self.svc.act(MusicAction::Close(key));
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
        self.art_logo = false;
        if let Some(bytes) = &src {
            match decode_art(ctx.dev, bytes, ART_DECODE_PX) {
                Ok(a) => {
                    self.art = Some(a.bitmap);
                    self.art_accent = a.accent;
                    self.art_logo = a.logo;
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
        if !matches!(a, MusicAction::PlayPause | MusicAction::Next | MusicAction::Prev | MusicAction::Seek(_)) {
            return;
        }
        if !matches!(a, MusicAction::Seek(_)) {
            self.pressed = Some((a, now));
        }
        if let Some(s) = &mut self.snap {
            local_update(s, a, now);
        }
        // A seek or track change is a real jump: don't hold the old time.
        self.shown_pos = None;
    }

    /// The round buttons at the left of the bottom row.
    fn draw_row(&mut self, p: &mut Painter, r: RectF, accent: Rgba, hits: &mut Vec<HitRegion>) {
        // The start page has the sites already, larger.
        let twice = self.snap.is_none() && !self.places.is_empty() && !self.lists_players();
        let slots: Vec<Option<Who>> = self.row.iter().map(|w| w.filter(|w| !(twice && matches!(w, Who::Site(_))))).collect();
        let view = Row {
            slots: &slots,
            players: &self.players,
            shown: self.snap.as_ref().map(|s| s.player),
            over: self.over,
            undo: self.undo,
            listed: self.lists_players(),
            accent,
        };
        view.draw(p, r, &mut self.brands, hits, &mut self.zones);
    }

    fn draw_list(&mut self, p: &mut Painter, r: RectF, accent: Rgba, hits: &mut Vec<HitRegion>) {
        let sites = self.row.iter().flatten().filter_map(|w| if let Who::Site(s) = w { Some(Listed::Site(*s)) } else { None });
        let mut all: Vec<Listed> = self.players.iter().filter(|p| !p.closed).map(Listed::Player).collect();
        // The sites only when the list was asked for: they are in the row else.
        if self.list == Some(true) {
            all.extend(sites);
        }
        List { all, shown: self.snap.as_ref().map(|s| s.player), over: self.over, accent }.draw(p, r, &mut self.brands, hits, &mut self.zones);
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
                p.icon(GLYPH_MUSIC, art, 30.0, theme.subtext);
            }
        }
        if !playing {
            p.round_rect(art, radius, Rgba(0, 0, 0, PAUSED_SHADE));
        }
        if look.disc {
            // Its label and hole, and a ring in the song's colour.
            let (cx, cy) = (art.x + ART / 2.0, art.y + ART / 2.0);
            p.round_rect_stroke(art, radius, 3.0, accent);
            p.circle(cx, cy, 11.0, accent);
            p.circle(cx, cy, 3.0, Rgba(theme.tint.0, theme.tint.1, theme.tint.2, 0xFF));
        } else if look.brow {
            p.round_rect(RectF { x: art.x - ART_BROW, y: art.y - 2.0, w: art.w + 2.0 * ART_BROW, h: 7.0 }, 3.5, accent);
        }
    }
}

impl Panel for MusicPanel {
    fn id(&self) -> PanelId {
        PanelId::Music
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        crate::ui::app_icons::start(ctx.tx.clone());
        self.set_row();
        self.open = true;
        if self.snap.is_none() {
            self.glint = crate::ui::glint::wanted().then(|| now_ms() + u64::from(crate::ui::glint::WAIT_MS));
        }
        self.find_places(ctx);
    }

    fn prepare(&mut self, ctx: &mut Ctx) {
        crate::ui::app_icons::start(ctx.tx.clone());
        self.find_places(ctx);
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.drag = None;
        self.volume_bar = None;
        self.over_volume = false;
        self.over = None;
        self.list = None;
        self.open = false;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let now = now_ms();
        self.zones.clear();
        self.undo = self.undo.filter(|u| now < u.until && self.players.iter().any(|p| p.key == u.key && p.closed));
        self.set_row();
        let Some(s) = self.snap.clone() else {
            self.volume_bar = None;
            self.over_volume = false;
            let right = empty::draw(p, area, self.last.as_ref(), crate::ui::glint::at(self.glint, now), if self.lists_players() { &[] } else { &self.places }, &mut self.brands, hits);
            if self.lists_players() {
                self.draw_list(p, right, theme.accent, hits);
            }
            let at = RectF { y: area.y + area.h - BUTTON_H, h: BUTTON_H, w: right.x - area.x - TEXT_GAP, ..area };
            return self.draw_row(p, at, theme.accent, hits);
        };
        let accent = self.accent(&theme);
        let key = (s.title.clone(), s.artist.clone());
        let last = self.shown_pos.as_ref().filter(|(k, _)| *k == key).map(|(_, p)| *p);
        let pos = steady_position(last, estimate_position(&s, now), s.playing);
        let note = lyric_note(self.lyrics_on, self.lines_for(&key, s.duration_ms));
        self.shown_pos = Some((key, pos));
        let list = self.lists_players();
        let sung = if list { None } else { self.lyrics_of(&s) };
        let at = places(area, list || sung.is_some(), p.look().brow);
        let phase = s.playing.then(|| wave_phase(now));
        let mut zones = Vec::new();
        // Under everything else, so that the buttons and the seek line win.
        let song = (!s.app_id.is_empty()).then(|| RectF { x: area.x, y: at.art.y - 4.0, w: at.text.x + at.text.w - area.x, h: ART + 8.0 });
        if let Some(r) = song {
            p.light_as(r, ART_RADIUS + 6.0);
            hits.push(HitRegion { rect: r, action: Action::Music(MusicAction::Open), drag: false });
            zones.push((r, Zone::Song));
        }
        self.draw_art(p, at.art, accent, s.playing);
        if self.over == Some(Zone::Song) && song.is_some() {
            draw_open_tip(p, at.art, &app_name(&s.app_id));
        }
        // Its x in the corner; the titles leave it room.
        let x = RectF { x: at.text.x + at.text.w - 32.0, y: at.art.y - 4.0, w: 32.0, h: 32.0 };
        draw_titles(p, at.text, 34.0, &s, accent);
        row::draw_x(p, x, self.over == Some(Zone::Close));
        if self.over == Some(Zone::Close) {
            let st = TextStyle { size: 11.0, weight: 600, color: theme.subtext, align: Align::Right, ..TextStyle::default() };
            p.text(tr("Stop and hide"), RectF { y: x.y + 7.0, h: 18.0, w: at.text.w - 36.0, ..at.text }, &st);
        }
        hits.push(HitRegion { rect: x, action: Action::Music(MusicAction::Close(s.player)), drag: false });
        zones.push((x, Zone::Close));
        let glow = self.pressed.and_then(|(a, at)| press_glow(now.saturating_sub(at)).map(|k| (a, k)));
        if let Some(side) = at.side {
            p.block(RectF { x: side.x - HALVES_GAP / 2.0, y: side.y + 6.0, w: 1.0, h: side.h - 12.0 }, soften(theme.text, 0x1C));
            if let Some(lines) = sung {
                let line = current_line(lines, pos);
                draw_lyrics(p, side, lines, line, line.map_or(0, |i| pos.saturating_sub(u64::from(lines[i].at_ms))));
            } else {
                self.draw_list(p, side, accent, hits);
            }
        }
        self.zones.append(&mut zones);
        let buttons = button_places(at.row);
        draw_controls(p, at.row, s.playing, accent, glow, hits);
        self.draw_volume(p, at.row, accent, hits);

        let duration = s.duration_ms;
        let frac = match (self.drag, duration) {
            (Some(f), _) => f,
            (None, 0) => 0.0,
            (None, d) => pos as f32 / d as f32,
        };
        draw_seek(p, at.seek, frac, phase, accent);
        if duration > 0 && !s.no_seek {
            hits.push(HitRegion {
                rect: RectF { y: at.seek.y - 14.0, h: 28.0, ..at.seek },
                action: Action::Music(MusicAction::Seek(0.0)),
                drag: true,
            });
        }
        let times = RectF { y: at.seek.y + TIMES_GAP + 2.0, h: TIMES_H, ..at.seek };
        let mono = TextStyle { size: 12.5, weight: 600, color: theme.subtext, ..TextStyle::default() };
        if duration > 0 {
            let shown_ms = (frac.clamp(0.0, 1.0) as f64 * duration as f64) as u64;
            p.text(&fmt_time(shown_ms), times, &mono);
            let rem = format!("-{}", fmt_time(left_ms(duration, shown_ms)));
            p.text(&rem, times, &TextStyle { align: Align::Right, ..mono });
            if let (Some(n), None) = (note, at.side) {
                p.text(tr(n), times, &TextStyle { size: 11.0, color: theme.subtext, align: Align::Center, ..TextStyle::default() });
            }
        } else {
            let left = if pos > 0 { fmt_time(pos) } else { "--:--".into() };
            p.text(&left, times, &mono);
            if at.side.is_none() {
                p.text("--:--", times, &TextStyle { align: Align::Right, ..mono });
            }
            let hint = TextStyle { size: 11.0, color: theme.subtext, align: if at.side.is_some() { Align::Right } else { Align::Center }, ..TextStyle::default() };
            p.text(tr("Player doesn't report progress"), RectF { x: times.x + 40.0, w: times.w - if at.side.is_some() { 40.0 } else { 80.0 }, ..times }, &hint);
        }
        // Last: its bubble goes over the times.
        self.draw_row(p, RectF { w: buttons[0].x - at.row.x - BUTTON_GAP, ..at.row }, accent, hits);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        match a {
            Action::Listen(i) => {
                if let Some(place) = self.places.get(*i) {
                    match place.site() {
                        Some(s) => super::open::go_to_site(s),
                        None => crate::controls::system::open(&place.target),
                    }
                    ctx.tx.send(AppEvent::CloseIsland);
                }
                false
            }
            Action::Music(MusicAction::Players) => {
                self.list = Some(!self.lists_players());
                true
            }
            Action::Music(MusicAction::Site(s)) => {
                super::open::go_to_site(*s);
                ctx.tx.send(AppEvent::CloseIsland);
                false
            }
            Action::Music(MusicAction::Close(key)) => {
                self.close(*key, now_ms());
                true
            }
            Action::Music(MusicAction::Undo { key, .. }) => {
                self.undo = None;
                if let Some(p) = self.players.iter_mut().find(|p| p.key == *key) {
                    p.closed = false;
                }
                if let Action::Music(m) = a {
                    self.svc.act(*m);
                }
                true
            }
            Action::Music(MusicAction::Hide(key)) => {
                if let Some(id) = self.players.iter().find(|p| p.key == *key).map(|p| p.app_id.clone()) {
                    let mut hidden = ctx.cfg.music.hidden.clone();
                    if !hidden.iter().any(|h| h.eq_ignore_ascii_case(&id)) {
                        hidden.push(id);
                    }
                    if let Err(e) = crate::settings::edit::save_key("music", "hidden", &crate::settings::edit::toml_array(&hidden)) {
                        log::debug(&format!("music, hide: {e:?}"));
                    }
                }
                false
            }
            Action::Music(MusicAction::Open) => {
                if let Some(s) = &self.snap {
                    let song = super::open::Song { app_id: s.app_id.clone(), title: s.title.clone() };
                    super::open::go_to(song, ctx.cfg.taskbar.pinned.clone().unwrap_or_default(), ctx.tx.clone());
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
                let key = self.volume_key.clone();
                if let Some((level, muted)) = self.volume
                    && let Some(a) = self.audio()
                {
                    let done = match &key {
                        Some(key) => a.set_app_mute(key, !muted),
                        None => a.set_speaker_mute(!muted),
                    };
                    match done {
                        Ok(()) => self.volume = Some((level, !muted)),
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
                    self.last = Some(empty::Last { title: s.title, artist: s.artist });
                }
                self.update_art(ctx);
                self.maybe_fetch_lyrics(ctx);
                // By the last reading now, by a new one in a moment.
                self.show_volume();
                self.sounds.ask();
                true
            }
            AppEvent::Players(all) => {
                self.players = all.clone();
                self.set_row();
                true
            }
            AppEvent::MusicPlaces => {
                let found = self.ask_places.as_ref().and_then(Lookup::known).unwrap_or_default();
                let changed = found != self.places;
                self.places = found;
                changed && self.snap.is_none()
            }
            AppEvent::Sounds => {
                let was = self.volume;
                self.show_volume();
                self.snap.is_some() && was != self.volume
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
            AppEvent::Lyrics { key, duration_ms, lines } => {
                if self.lyrics_pending.as_ref().is_some_and(|(k, d)| k == key && d == duration_ms) {
                    self.lyrics_pending = None;
                }
                if self.lyrics.len() >= LYRICS_CACHE {
                    self.lyrics.pop_front();
                }
                self.lyrics.push_back((key.clone(), *duration_ms, lines.clone()));
                true
            }
            _ => false,
        }
    }

    fn on_hover(&mut self, x: f32, y: f32) {
        self.over_volume = self.volume_bar.is_some_and(|r| r.contains(x, y));
    }

    fn on_point(&mut self, at: Option<(f32, f32)>) -> bool {
        let over = at.and_then(|(x, y)| self.zones.iter().rev().find(|(r, _)| r.contains(x, y)).map(|z| z.1));
        std::mem::replace(&mut self.over, over) != over
    }

    fn menu_at(&self, x: f32, y: f32) -> Vec<(String, Action)> {
        let key = match self.zones.iter().rev().find(|(r, _)| r.contains(x, y)).map(|z| z.1) {
            Some(Zone::Button(Who::Player(k)) | Zone::ButtonClose(k) | Zone::Listed(k) | Zone::ListedClose(k)) => k,
            Some(Zone::Song | Zone::Close) => match &self.snap {
                Some(s) => s.player,
                None => return Vec::new(),
            },
            _ => return Vec::new(),
        };
        let Some(p) = self.choosable().find(|p| p.key == key) else { return Vec::new() };
        vec![
            (tr("Stop and hide").to_string(), Action::Music(MusicAction::Close(key))),
            (trf("Never show {} here", &[&app_name(&p.app_id)]), Action::Music(MusicAction::Hide(key))),
        ]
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
        // Undo goes away by itself.
        let undo = self.undo.map(|u| u.until.saturating_sub(now_ms()) as u32 + 10);
        if self.snap.is_none() {
            // Only until the glint is over.
            return self.glint.filter(|g| now_ms() < g + crate::ui::glint::MS).map(|_| crate::ui::glint::FRAME_MS).or(undo);
        }
        let moving = self.snap.as_ref().is_some_and(|s| s.playing && s.duration_ms > 0);
        let age = self.pressed.map(|(_, at)| now_ms().saturating_sub(at));
        frame_interval(moving, age).or(undo)
    }

    fn live(&self) -> Option<Live> {
        let s = self.snap.as_ref()?;
        if !s.playing {
            return None;
        }
        let (lyric, next_lyric_ms) = if self.lyrics_on && self.closed_lyrics_on {
            let pos = estimate_position(s, now_ms());
            self.lines_for(&(s.title.clone(), s.artist.clone()), s.duration_ms)
                .map(|lines| live_lyric(lines, pos))
                .unwrap_or((None, None))
        } else {
            (None, None)
        };
        Some(Live {
            art: self.art.clone(),
            color: self.art_accent.unwrap_or(Rgba(0xFF, 0xFF, 0xFF, 0xFF)),
            coloured: self.art.is_some() && !self.art_logo,
            playing: true,
            title: s.title.clone(),
            artist: s.artist.clone(),
            lyric,
            next_lyric_ms,
            played: played(estimate_position(s, now_ms()), s.duration_ms),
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
    fn the_ring_shows_how_much_has_played_and_moves_a_hundredth_at_a_time() {
        assert_eq!(played(50_000, 200_000), Some((0.25, 2_000)));
        assert_eq!(played(10, 20_000).unwrap().1, 1_000, "never more than once a second");
        assert_eq!(played(0, 7_200_000).unwrap().1, 5_000);
        assert_eq!(played(300, 200).unwrap().0, 1.0);
        assert_eq!(played(300, 0), None, "a live stream has no end");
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
    fn the_line_follows_a_pause_a_seek_and_the_next_track() {
        let mut m = playing();
        let line = |m: &MusicPanel, now: u64| {
            let s = m.snap.as_ref().unwrap();
            m.lyrics_of(s).and_then(|l| current_line(l, estimate_position(s, now)).map(|i| l[i].text.clone()))
        };
        let set = |m: &mut MusicPanel, playing: bool, pos: u64, at: u64| {
            let s = m.snap.as_mut().unwrap();
            (s.playing, s.position_ms, s.updated_at_ms) = (playing, pos, at);
        };
        set(&mut m, true, 83_000, 1_000);
        assert_eq!(line(&m, 1_000).as_deref(), Some("And the lights come on below"));
        assert_eq!(line(&m, 6_000).as_deref(), Some("One by one by one"), "five seconds on");
        set(&mut m, false, 88_000, 6_000);
        assert_eq!(line(&m, 60_000).as_deref(), Some("One by one by one"), "paused: it stays");
        set(&mut m, true, 88_000, 60_000);
        assert_eq!(line(&m, 67_000).as_deref(), Some("Paper lanterns in the wind"));
        set(&mut m, true, 66_500, 67_000);
        assert_eq!(line(&m, 67_000).as_deref(), Some("The road runs home along the river"), "back at once");
        // The next video's title, first still with the last one's length.
        m.snap.as_mut().unwrap().title = "Another song".into();
        assert_eq!(line(&m, 67_000), None);
        m.lyrics.push_back((("Another song".into(), "The Paper Lanterns".into()), 214_000, Vec::new()));
        m.snap.as_mut().unwrap().duration_ms = 187_000;
        let s = m.snap.clone().unwrap();
        assert!(m.lines_for(&(s.title, s.artist), s.duration_ms).is_none(), "asked again with its own length");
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

    fn player(key: u32, app: &str, title: &str, playing: bool) -> Player {
        Player { key, app_id: app.into(), title: title.into(), playing, closed: false }
    }

    fn playing() -> MusicPanel {
        let (tx, _rx) = EventSender::new(Default::default());
        let mut m = MusicPanel::new(tx);
        m.snap = Some(MediaSnapshot {
            app_id: "Spotify.exe".into(),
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
            player: 1,
        });
        m.players = vec![player(1, "Spotify.exe", "Evening over the hills", true)];
        m.art_accent = Some(Rgba(0xFF, 0xA8, 0x8C, 0xFF));
        m.volume = Some((0.62, false));
        m.lyrics_on = true;
        let line = |at_ms, text: &str| LyricLine { at_ms, text: text.into() };
        m.lyrics.push_back((("Evening over the hills".into(), "The Paper Lanterns".into()), 214_000, vec![
            line(66_000, "The road runs home along the river"),
            line(73_000, "The day has put its tools away"),
            line(80_000, "And the lights come on below"),
            line(88_000, "One by one by one"),
            line(95_000, "Paper lanterns in the wind"),
            line(102_000, "Leave a window open"),
            line(110_000, "I'll be there by evening"),
        ]));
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

    /// What a click at each place does, with everything drawn.
    fn drawn(m: &mut MusicPanel) -> Vec<HitRegion> {
        let mut found = Vec::new();
        // Each picture has a device of its own, and logos belong to one.
        m.brands = Brands::default();
        shot::tab(PanelId::Music, |p, area, hits| {
            // The tabs' own places come first.
            let tabs = hits.len();
            m.draw(p, area, hits);
            assert!(hits[tabs..].iter().all(|h| h.rect.x >= area.x - 0.01 && h.rect.x + h.rect.w <= area.x + area.w + 0.01), "all inside the tab");
            found = hits[tabs..].to_vec();
        });
        found
    }

    fn does(hits: &[HitRegion], want: impl Fn(&MusicAction) -> bool) -> Vec<RectF> {
        hits.iter().filter(|h| matches!(&h.action, Action::Music(a) if want(a))).map(|h| h.rect).collect()
    }

    fn point(m: &mut MusicPanel, r: RectF) {
        m.on_point(Some((r.x + r.w / 2.0, r.y + r.h / 2.0)));
    }

    #[test]
    fn every_open_player_can_be_chosen_with_a_large_button() {
        for (n, lyrics) in [(1, false), (2, false), (3, true), (6, false), (6, true)] {
            let mut m = playing();
            m.lyrics_on = lyrics;
            m.players = (1..=n).map(|i| player(i, "Chrome", &format!("Song {i}"), i == 1)).collect();
            let hits = drawn(&mut m);
            let chosen = does(&hits, |a| matches!(a, MusicAction::Pick(_) | MusicAction::Players | MusicAction::Site(_)));
            assert!(chosen.iter().all(|r| r.h >= 32.0 && r.w >= 32.0), "{n}: easy to hit");
            let more = !does(&hits, |a| *a == MusicAction::Players).is_empty();
            if more {
                m.list = Some(true);
            }
            let hits = drawn(&mut m);
            for k in 1..=n {
                assert!(!does(&hits, |a| *a == MusicAction::Pick(k)).is_empty(), "{n} players, lyrics {lyrics}: number {k}");
            }
            for s in super::super::open::Site::ALL {
                assert!(!does(&hits, |a| *a == MusicAction::Site(s)).is_empty(), "{n} players: {s:?}");
            }
        }
    }

    #[test]
    fn the_shown_player_and_each_button_have_an_x() {
        let mut m = playing();
        m.players.push(player(2, "Chrome", "Ten things to cook this week", false));
        let hits = drawn(&mut m);
        assert_eq!(does(&hits, |a| *a == MusicAction::Close(1)).len(), 1, "on the song, always");
        assert!(does(&hits, |a| *a == MusicAction::Close(2)).is_empty(), "on a button only when it is pointed at");
        let button = does(&hits, |a| *a == MusicAction::Pick(2))[0];
        point(&mut m, button);
        let x = does(&drawn(&mut m), |a| *a == MusicAction::Close(2))[0];
        assert!(x.w >= 32.0 && x.h >= 32.0);
        assert!(x.y + x.h >= button.y - 0.01, "no gap on the way from the button to its x");
        // On the x the bubble stays, and a click there is the x's.
        point(&mut m, x);
        assert_eq!(m.over, Some(Zone::ButtonClose(2)));
        assert_eq!(crate::ui::hit::hit_test(&drawn(&mut m), x.x + 16.0, x.y + 16.0).map(|h| h.action.clone()), Some(Action::Music(MusicAction::Close(2))));
    }

    #[test]
    fn a_closed_player_leaves_and_can_be_brought_back_for_a_while() {
        let mut m = playing();
        m.players.push(player(2, "Chrome", "", true));
        m.open = true;
        drawn(&mut m);
        let before = m.row.clone();
        m.close(2, now_ms());
        assert_eq!(m.row, before, "its button is Undo now");
        let undo = MusicAction::Undo { key: 2, play: true };
        assert!(!does(&drawn(&mut m), |a| *a == undo).is_empty());
        assert!(m.tick_ms().is_some(), "looks again when that is over");
        m.undo.as_mut().unwrap().until = 0;
        assert!(does(&drawn(&mut m), |a| *a == undo || *a == MusicAction::Pick(2)).is_empty(), "then it is gone");
        assert_eq!((m.row[0], m.row[1]), (before[0], None), "and nobody moved");
        // It plays again: back, and in its place.
        m.players[1].closed = false;
        drawn(&mut m);
        assert_eq!(m.row, before);
    }

    #[test]
    fn the_last_one_closed_leaves_the_start_page_with_undo() {
        let mut m = playing();
        m.close(1, now_ms());
        m.snap = None;
        let hits = drawn(&mut m);
        assert!(!does(&hits, |a| matches!(a, MusicAction::Undo { key: 1, play: true })).is_empty());
        // It vanished while the pointer was on its way: nothing is left to
        // bring back, and closing or choosing it does nothing.
        m.players.clear();
        assert!(does(&drawn(&mut m), |a| matches!(a, MusicAction::Undo { .. })).is_empty());
        m.close(1, now_ms());
        assert_eq!(m.undo, None);
    }

    #[test]
    fn a_right_click_on_a_player_offers_to_hide_its_app() {
        let mut m = playing();
        m.players.push(player(2, "Claude_pz!Claude", "", false));
        let at = does(&drawn(&mut m), |a| *a == MusicAction::Pick(2))[0];
        let menu = m.menu_at(at.x + 10.0, at.y + 10.0);
        assert_eq!(menu.iter().map(|i| i.1.clone()).collect::<Vec<_>>(), [Action::Music(MusicAction::Close(2)), Action::Music(MusicAction::Hide(2))]);
        assert!(menu[1].0.contains("Claude"));
        assert!(m.menu_at(-5.0, -5.0).is_empty(), "elsewhere the app's own menu");
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_music_players() {
        let three = || {
            let mut m = playing();
            m.players = vec![player(1, "Spotify.exe", "Evening over the hills", true), player(2, "Chrome", "Ten things to cook this week", true), player(3, "vlc.exe", "", false)];
            m
        };
        let take = |name: &str, m: &mut MusicPanel| {
            m.brands = Brands::default();
            shot::tab_as(name, PanelId::Music, |p, area, hits| {
                m.art = m.snap.is_some().then(|| shot::landscape(p, 320, 320, 0));
                m.draw(p, area, hits);
            });
        };
        take("tab-music-players-one", &mut playing());
        take("tab-music-players-three", &mut three());
        let mut m = three();
        let at = does(&drawn(&mut m), |a| *a == MusicAction::Pick(2))[0];
        point(&mut m, at);
        take("tab-music-players-tip", &mut m);
        let x = does(&drawn(&mut m), |a| *a == MusicAction::Close(2))[0];
        point(&mut m, x);
        take("tab-music-players-x", &mut m);
        let mut m = three();
        m.close(2, now_ms());
        take("tab-music-players-undo", &mut m);
        let mut m = three();
        m.list = Some(true);
        take("tab-music-players-list", &mut m);
        let mut m = three();
        m.lyrics_on = false;
        take("tab-music-players-no-lyrics", &mut m);
        let mut m = playing();
        m.players.push(player(2, "Chrome", "", false));
        take("tab-music-players-two", &mut m);
        // Only a paused sound that stepped aside: the start page.
        let mut m = playing();
        m.snap = None;
        m.players = vec![player(1, "Claude_pz!Claude", "", false)];
        m.places = empty::sample();
        take("tab-music-players-start", &mut m);
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_music_long_lyrics() {
        let mut m = playing();
        for l in &mut m.lyrics[0].2 {
            l.text = match l.at_ms {
                73_000 => "The day has put its many tools away behind the garden wall".into(),
                80_000 => "And all the little lights come on below the hills where we were young".into(),
                88_000 => String::new(),
                95_000 => "Paper lanterns in the wind, paper lanterns over the water".into(),
                _ => continue,
            };
        }
        shot::tab_as("tab-music-long-lyrics", PanelId::Music, |p, area, hits| {
            m.art = Some(shot::landscape(p, 320, 320, 0));
            m.draw(p, area, hits);
        });
        m.lyrics[0].2.clear();
        shot::tab_as("tab-music-none-found", PanelId::Music, |p, area, hits| {
            m.art = Some(shot::landscape(p, 320, 320, 0));
            m.draw(p, area, hits);
        });
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_music_no_lyrics() {
        let mut m = playing();
        (m.lyrics_on, m.over) = (false, Some(Zone::Song));
        shot::tab_as("tab-music-no-lyrics", PanelId::Music, |p, area, hits| {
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
    fn a_click_on_the_song_opens_its_player_and_the_buttons_keep_theirs() {
        let mut m = playing();
        if let Some(s) = m.snap.as_mut() {
            s.app_id = "Brave".into();
        }
        let mut got = Vec::new();
        shot::tab(PanelId::Music, |p, area, hits| {
            m.draw(p, area, hits);
            got = hits.clone();
        });
        let song = m.zones.iter().find(|z| z.1 == Zone::Song).unwrap().0;
        let what = |x: f32, y: f32| crate::ui::hit::hit_test(&got, x, y).map(|h| h.action.clone());
        let open = Some(Action::Music(MusicAction::Open));
        assert_eq!(what(song.x + 40.0, song.y + 40.0), open, "the cover");
        assert_eq!(what(song.x + song.w - 10.0, song.y + 40.0), open, "beside the title");
        for h in got.iter().filter(|h| Some(&h.action) != open.as_ref()) {
            let c = (h.rect.x + h.rect.w / 2.0, h.rect.y + h.rect.h / 2.0);
            assert_eq!(what(c.0, c.1), Some(h.action.clone()));
        }
        assert!(m.on_point(Some((song.x + 40.0, song.y + 40.0))) && m.on_point(None), "the hint comes and goes");
    }

    #[test]
    fn the_halves_and_the_row_keep_apart_at_any_width() {
        for w in [470.0, 482.0, 640.0, 760.0] {
            let area = RectF { x: 14.0, y: 14.0, w, h: 218.0 };
            for halves in [false, true] {
                let at = places(area, halves, true);
                let end = at.side.map_or(area.x + area.w, |s| s.x - HALVES_GAP);
                assert!(at.text.x > at.art.x + at.art.w && at.text.x + at.text.w <= end + 0.01, "{w}");
                assert!(at.text.w >= 90.0, "{w}: room for the title");
                assert!((at.seek.x + at.seek.w - end).abs() < 1.0, "{w}: the seek line fills its half");
                assert!(at.seek.y + TIMES_GAP + 2.0 + TIMES_H <= at.row.y, "{w}: the times end above the row");
                assert_eq!(at.row.y + at.row.h, area.y + area.h, "{w}");
            }
            let [prev, play, next] = button_places(places(area, true, true).row);
            assert!(((prev.x + next.x + next.w) / 2.0 - area.x - area.w / 2.0).abs() < 1.0, "{w}: in the middle");
            assert!([prev, play, next].iter().all(|b| b.w >= 40.0 && b.h >= 40.0), "easy to hit");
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
            let ctl = places(area, false, true).row;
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
